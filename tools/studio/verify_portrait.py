"""Exercise a reviewed portrait through the real stdio MCP server and render a pose grid."""
import argparse
import csv
import hashlib
import io
import itertools
import json
from pathlib import Path
import subprocess
import time

from PIL import Image
from portrait import Client


def check_pose(png, side):
    with Image.open(io.BytesIO(png)) as image:
        assert image.size == (side, side) and image.mode == "RGBA"
        alpha = image.getchannel("A")
        assert alpha.getbbox() and alpha.getextrema()[1] > 200, "Pose has no opaque artwork"
        return hashlib.sha256(image.tobytes()).hexdigest()


def grid(call, root, side):
    guide = json.loads((root / "guide.json").read_bytes())
    w, h = guide["size"]
    left, right = [eye["iris"] for eye in guide["eyes"]]
    x = (left[0] + right[0] - w) / 2
    y = (left[1] + right[1] + 2 * guide["mouth"][1][1] - 2 * h) / 4
    half = 1.72 * (right[0] - left[0])
    view = dict(width=side, height=side, bounds=[x-half, y-half, x+half, y+half])
    path = root / "portrait.inx"
    before = hashlib.sha256(path.read_bytes()).digest()
    model = call("open", path=str(path))["model"]
    parameters = {p["name"]: str(p["uuid"]) for p in model["param"]}
    children = model["nodes"]["children"]
    by_name = {n["name"]: n for n in children}
    assert len(by_name) == len(children)
    with (root / "parts.csv").open(newline="") as stream:
        rows = list(csv.DictReader(stream))
        assert [int(r["node"]) for r in rows] == [n["uuid"] for n in children]
        assert [r["layer"] for r in rows] == list(by_name)
    with (root / "controls.csv").open(newline="") as stream:
        for row in csv.DictReader(stream):
            assert row["uuid"] == parameters[row["parameter"]]
            assert row["layer"] == "Root" or row["layer"] in by_name
    for eye in ("L", "R"):
        assert by_name["Iris." + eye]["masks"][0]["source"] == by_name["Sclera." + eye]["uuid"]
    output = root / "poses"
    output.mkdir()
    neutral = call("render", **view)
    (output / "neutral.png").write_bytes(neutral)
    neutral_hash = check_pose(neutral, side)
    for key in ("ParamEyeLOpen", "ParamEyeROpen", "ParamEyeBallX", "ParamEyeBallY", "ParamMouthOpenY",
                "ParamMouthForm", "ParamCheek", "ParamMouthLeft", "ParamMouthRight"):
        values = {parameters[key]: [0 if key.endswith("Open") else 1, 0]}
        png = call("render", **view, values=values)
        assert check_pose(png, side) != neutral_hash, f"Inactive control {key}"
        (output / (key + ".png")).write_bytes(png)
    results = []
    for i, (yaw, pitch, roll) in enumerate(itertools.product((-30, 0, 30), repeat=3)):
        pose = dict(ParamAngleX=yaw, ParamAngleY=pitch, ParamAngleZ=roll, ParamEyeBallX=(-.8, .3, .8)[i % 3],
                    ParamEyeBallY=(.4, -.7, 0)[i % 3], ParamEyeLOpen=(1, 0, .55)[(i // 3) % 3],
                    ParamEyeROpen=(1, 0, 1)[i % 3], ParamMouthOpenY=(.35, 1, .78)[(i // 9) % 3],
                    ParamMouthForm=.75, ParamMouthLeft=.25, ParamCheek=.4, Hair1=(-.6, .2, .8)[i % 3])
        values = {parameters[name]: [value, 0] for name, value in pose.items()}
        png = call("render", **view, values=values)
        digest = check_pose(png, side)
        assert digest != neutral_hash
        filename = f"{i:02d}.png"
        (output / filename).write_bytes(png)
        results.append(dict(file=filename, sha256=digest, values=pose))
    if all(guide["angles"]):
        assert len({r["sha256"] for r in results}) == 27
    assert check_pose(call("render", **view), side) == neutral_hash
    assert hashlib.sha256(path.read_bytes()).digest() == before
    (output / "poses.json").write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
    return dict(layers=len(children), controls=len(parameters), poses=len(results),
                vertices=sum(len(n["mesh"]["verts"]) // 2 for n in children))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="New output directory, or existing portrait for grid only")
    parser.add_argument("--core", type=Path, default=Path("out/rust/release/soul2d-core"))
    parser.add_argument("--source", type=Path)
    parser.add_argument("--guide", type=Path)
    parser.add_argument("--side", type=int, default=448)
    args = parser.parse_args()
    if bool(args.source) != bool(args.guide):
        parser.error("Specify --source and --guide together")
    root = args.output.resolve()
    with subprocess.Popen([args.core, "--mcp"], encoding="utf-8", stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        try:
            call = Client(proc)
            start = time.monotonic()
            if args.source:
                before = call("snapshot")
                files = (args.source, args.guide)
                original = [hashlib.sha256(p.read_bytes()).digest() for p in files]
                call("portrait_generate", path=str(args.source.resolve()), guidePath=str(args.guide.resolve()),
                     output=str(root), plateLayers=["Head", "Closed.L"])
                assert before == call("snapshot")
                assert original == [hashlib.sha256(p.read_bytes()).digest() for p in files]
            built = time.monotonic()
            summary = grid(call, root, args.side)
            print(json.dumps(dict(artwork=root.name, buildSeconds=round(built-start, 3),
                                  gridSeconds=round(time.monotonic()-built, 3), **summary)))
        finally:
            proc.stdin.close()
            proc.wait(timeout=10)


if __name__ == "__main__":
    main()
