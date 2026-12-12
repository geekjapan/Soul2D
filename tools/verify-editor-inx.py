#!/usr/bin/env python3
"""Replay the object and stroke checks in a real editor and sample the visible INX viewport on private X11."""

import argparse
import json
from pathlib import Path
import runpy
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
DESKTOP = runpy.run_path(str(TOOLS / "verify-editor-model3.py"))
PEER, NATIVE, BG = (DESKTOP[key] for key in ("PEER", "NATIVE", "BG"))
OBJECTS = runpy.run_path(str(TOOLS / "verify-model-objects.py"))
STROKES = runpy.run_path(str(TOOLS / "verify-strokes.py"))
decode = OBJECTS["workflow"]["decode_png"]
ZOOM = 12


def samples(rgba):
    # The headless fixture spans [-16,16] at four pixels per world unit. Skip edges and gradients.
    for y in range(2, 128, 4):
        for x in range(2, 128, 4):
            colors = {tuple(rgba[i:i+4]) for row in (y-1, y) for col in (x-1, x)
                      for i in [(row*128 + col)*4]}
            if len(colors) == 1:
                r, g, b, a = colors.pop()
                visible = tuple(round((v*a + bg*(255-a))/255) for v, bg in zip((r, g, b), BG))
                yield (x-64)/4, (y-64)/4, visible


def gradient_samples(rect, width):
    # Evaluate the red-to-blue, opaque-to-transparent ribbon at each window pixel center.
    # Rounding the location of a 128px render sample can move it half a screen pixel.
    x0, _, x1, _ = rect
    center = (x0 + x1) / 2
    for col in range(22, 108, 4):
        x = (col + .5 - 64) / 4
        pixel = int(center + x*ZOOM)
        world = (pixel + .5 - center)*width / ((x1 - x0)*ZOOM)
        t = (world + 12) / 24
        visible = tuple(round(255*c*(1-t) + bg*t) for c, bg in zip((1-t, 0, t), BG))
        for y in (-1.375, -.375, .625, 1.625):
            yield x, y, visible


class Window:
    def __init__(self, peer, folder, report):
        self.peer, self.folder, self.report = peer, folder, report
        self.rect, self.view_size = None, None

    def read(self, uri):
        return json.loads(self.peer.rpc("resources/read", dict(uri=uri))["contents"][0]["text"])

    def call(self, name, args=None):
        result = self.peer.rpc("tools/call", dict(name=name, arguments=args or {}))
        if result.get("isError"):
            raise RuntimeError(f"{name}: {result['content'][0]['text']}")
        if name == "new":
            self.peer.op("editor_viewport_set", background=list(BG), vertices=False, bounds=False, orientation=False)
            self.peer.op("editor_grid_set", show=False)
            self.peer.op("editor_guides_set", show=False)
        if name == "render":
            # A render override is local to that request. Show it on the live model too.
            values = args.get("values", {})
            before = self.peer.snapshot() if values else None
            try:
                for key, value in values.items():
                    self.peer.op("value_set", id=int(key), value=value)
                self.inspect(Path(args["path"]))
            finally:
                for key in values:
                    self.peer.op("value_set", id=int(key), value=before["values"][key])
            if before is not None:
                assert self.peer.snapshot() == before
        if "structuredContent" in result:
            return result["structuredContent"]
        return json.loads(result["content"][0]["text"])

    def inspect(self, path):
        w, h, rgba = decode(path.read_bytes())
        assert (w, h) == (128, 128)
        flat = list(samples(rgba))
        camera = self.peer.op("editor_camera_set", centre=[0, 0], zoom=ZOOM, mirror=False)["camera"]
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            rgb, capture = NATIVE["capture"](self.folder, "window-" + path.stem, deadline)
            # Creating an animation opens the timeline and changes both viewport dimensions.
            if self.view_size != camera["viewSize"]:
                self.rect, _ = NATIVE["viewport"](1600, 1000, rgb, camera["viewSize"])
                self.view_size = camera["viewSize"]
            x0, y0, x1, y1 = self.rect
            probes = flat.copy()
            if path.stem == "gradient":
                probes.extend(gradient_samples(self.rect, self.view_size[0]))
            visible = sum(c != BG for x, y, c in probes)
            assert visible >= 20
            missed = []
            maximum = 0
            for x, y, expected in probes:
                px, py = int((x0+x1)/2 + x*ZOOM), int((y0+y1)/2 + y*ZOOM)
                assert x0 < px < x1 and y0 < py < y1
                offset = 3*(py*1600+px)
                actual = tuple(rgb[offset:offset+3])
                maximum = max(maximum, *(abs(a-b) for a, b in zip(actual, expected)))
                if not NATIVE["close_color"](actual, expected, 2):
                    missed.append((x, y, actual, expected))
            if not missed:
                self.report[path.stem] = dict(capture=capture, render=PEER.digest(path),
                                              samples=len(probes), visible=visible, maxChannel=maximum)
                print(self.folder.name, path.stem, visible, "foreground samples", flush=True)
                return
            if time.monotonic() + 2 >= deadline:
                raise AssertionError(f"{path.stem}: {len(missed)} mismatches, first {missed[:4]}")
        raise TimeoutError(path.stem)


def verify(editor, output):
    report = dict(status="FAIL", editor=PEER.digest(editor))
    try:
        for name, script in (("objects", OBJECTS), ("strokes", STROKES)):
            folder = output / name
            folder.mkdir()
            report[name] = {}
            with DESKTOP["editor_session"](editor, folder) as peer:
                script["create"](Window(peer, folder, report[name]), folder)
        assert set(report["objects"]) >= {"plain", "multiply", "screen", "opacity", "overlap",
                                          "inside", "outside", "offscreen", "faded", "rest", "turned"}
        assert set(report["strokes"]) >= {"base", "middle", "timeline", "timeline-form", "gradient",
                                          "resized", "masked", "inverted", "alpha-mask", "pose-0", "pose-1"}
        report["status"] = "PASS"
    finally:
        (output / "result.json").write_text(json.dumps(report, indent=2)+"\n", encoding="utf-8")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--editor", type=Path, default=TOOLS.parent / "out/rust/debug/soul2d-editor")
    p.add_argument("--output", type=Path, help="New directory for screenshots, editor transcripts and reports")
    args = p.parse_args()
    if args.output:
        args.output.mkdir(mode=0o700, parents=True)
        verify(args.editor.resolve(), args.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-inx-window-") as directory:
            verify(args.editor.resolve(), Path(directory))
