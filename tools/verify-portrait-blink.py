#!/usr/bin/env python3
"""Check the simple portrait helper's blinks through a real MCP process. Requires Pillow."""
import argparse
import hashlib
import io
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory

from PIL import Image, ImageDraw

STUDIO = Path(__file__).resolve().parent / "studio"
sys.path.insert(0, str(STUDIO))
from portrait import Client


def draw_chart(path, size):
    image = Image.new("RGBA", (size, size))
    draw = ImageDraw.Draw(image)

    def box(x, y, w, h):
        return tuple(round(n*size/1024) for n in (x-w, y-h, x+w, y+h))

    draw.ellipse(box(512, 431, 378, 403), "#333056")
    draw.ellipse(box(512, 436, 292, 321), "#ffe5ce")
    draw.ellipse(box(512, 968, 405, 244), "#585293")
    draw.ellipse(box(512, 655, 52, 9), "#88355b")
    for x in (372, 652):
        draw.ellipse(box(x, 380, 55, 7), "#472541")
        draw.ellipse(box(x, 476, 81, 56), "white", "#382449", width=round(size/146))
        draw.ellipse(box(x, 471, 51, 59), "#38aeaa", "#252349", width=round(size/205))
        draw.ellipse(box(x, 462, 23, 37), "#252349")
    image.save(path)


def check(call, model, size, resolution):
    ids = {p["name"]: str(p["uuid"]) for p in model["param"]}
    assert len(ids) == 17

    def eyes(side, amount, gaze=0):
        values = {ids["ParamEye"+side+"Open"]: [amount, 0], ids["ParamEyeBallX"]: [gaze, 0],
                  ids["ParamEyeBallY"]: [-gaze, 0]}
        png = call("render", width=resolution, height=resolution, values=values,
                   bounds=[-size/2, -size/2, size/2, size/2])
        frame = Image.open(io.BytesIO(png)).convert("RGBA")
        return {key: frame.crop(tuple(round(v*resolution/1024) for v in (x-82, 410, x+82, 536)))
                for key, x in (("L", 372), ("R", 652))}

    def measure(region):
        r, g, b, a = [channel.tobytes() for channel in region.split()]
        assert min(a) >= 235, "Background exposed inside the eye"
        iris = sum(green-red > 38 and blue-red > 35 for red, green, blue in zip(r, g, b))
        ink = sum(max(pixel) < 105 for pixel in zip(r, g, b))
        return iris, ink

    neutral = eyes("L", 1)
    for side, other in (("L", "R"), ("R", "L")):
        opened = measure(neutral[side])[0]
        assert opened > resolution**2 * .002
        for amount in (.5, .24):
            view = eyes(side, amount)
            assert view[other].tobytes() == neutral[other].tobytes()
            fraction = measure(view[side])[0]/opened
            assert abs(fraction-amount) < .1, (side, resolution, amount, fraction)
        for gaze in (0, 1, -1):
            view = eyes(side, 0, gaze)
            iris, ink = measure(view[side])
            assert not iris, (side, resolution, gaze, "Iris leaked through the lid", iris)
            assert .00025 < ink / resolution**2 < .0025, (side, resolution, gaze, "Check the lash", ink)
            opened_view = eyes(side, 1, gaze)
            assert view[other].tobytes() == opened_view[other].tobytes()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, required=True)
    parser.add_argument("--size", type=int, choices=(512, 1024, 1026, 2048), default=1024)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions")
    core = args.core.resolve()
    with TemporaryDirectory() as temp:
        source, out = Path(temp)/"art.png", Path(temp)/"rig"
        draw_chart(source, args.size)
        before = hashlib.sha256(source.read_bytes()).digest()
        x, y, brow, mouth = [str(round(n*args.size/1024)) for n in (372, 476, 380, 655)]
        subprocess.run([sys.executable, "-B", STUDIO/"portrait.py", source, out, "--core", core,
                        "--eye", x, y, "--brow", brow, "--mouth", mouth, "--psd", "--verify"], check=True)
        assert hashlib.sha256(source.read_bytes()).digest() == before
        with subprocess.Popen([core, "--mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as proc:
            try:
                call = Client(proc)
                model = call("open", path=str(out/"portrait.inx"))["model"]
                for resolution in (args.size, 384):
                    check(call, model, args.size, resolution)
            finally:
                proc.stdin.close()
                proc.wait(timeout=15)
    print("PASS independent full and partial blinks, gaze and coverage at", args.size, "and 384 px")


if __name__ == "__main__":
    main()
