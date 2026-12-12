#!/usr/bin/env python3
"""Compare Soul2D runtime preview with its editable import on a local model3 package."""

import argparse
import contextlib
import hashlib
import itertools
import json
import math
import runpy
import subprocess
import tempfile
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[1]
pack = runpy.run_path(str(ROOT / "tools/verify-can3-key-structure.py"))["caff_pack"]


@contextlib.contextmanager
def session(core):
    with subprocess.Popen([core], stdin=subprocess.PIPE, stdout=subprocess.PIPE, encoding="utf-8") as process:
        def call(op, **args):
            process.stdin.write(json.dumps(dict(op=op, **args), allow_nan=False) + "\n")
            process.stdin.flush()
            line = process.stdout.readline()
            if not line:
                raise RuntimeError(f"{op} ended without a response")
            reply = json.loads(line)
            if not reply["succeeded"]:
                raise RuntimeError(f"{op} failed: {reply.get('message')}")
            return reply["result"]

        try:
            yield call
        finally:
            process.stdin.close()
            assert process.wait(timeout=15) == 0


def compare(reference, actual):
    parts = {part["id"]: part for part in actual}
    assert len(parts) == len(actual) == len(reference) and set(parts) == {part["id"] for part in reference}
    displacements = []
    opacity, zsort = 0.0, 0.0
    for source in reference:
        result = parts[source["id"]]
        assert source["indices"] == result["indices"] and len(source["vertices"]) == len(result["vertices"])
        for before, after in zip(source["vertices"], result["vertices"]):
            displacements.append(math.dist(before, after))
        opacity = max(opacity, abs(source.get("opacity", 1.0) - result.get("opacity", 1.0)))
        zsort = max(zsort, abs(source["zsort"] - result["zsort"]))
    return dict(parts=len(parts), vertices=len(displacements),
                orderMatches=list(parts) == [part["id"] for part in reference],
                maxDisplacement=max(displacements), maxOpacity=opacity, maxZSort=zsort)


def clip(out, parameter, amount):
    xml = (ROOT / "rust/tests/fixtures/can3-key-editor.xml").read_text(encoding="utf-8")
    xml = xml.replace("ParamTest", escape(parameter, {'"': "&quot;"}))
    xml = xml.replace('xs.n="doubleValue">1<', f'xs.n="doubleValue">{amount}<')
    xml = xml.replace('xs.n="rangeMax">1<', f'xs.n="rangeMax">{amount}<')
    xml = xml.replace('xs.n="curMax">1.0000<', f'xs.n="curMax">{amount}<')
    path = out / "preview.can3"
    path.write_bytes(pack(xml.encode("utf-8")))
    return path


def render(call, name, bounds, **options):
    call("render", path=str(name), width=240, height=480, bounds=bounds, **options)
    raw = name.read_bytes()
    assert raw.startswith(b"\x89PNG\r\n\x1a\n")
    return hashlib.sha256(raw).hexdigest()


def pixels(reference, imported):
    """Count source RGBA differences separately from PNG encoding differences."""
    def rgba(path):
        result = subprocess.run(["convert", str(path), "-depth", "8", "RGBA:-"], check=True,
                                capture_output=True, timeout=30)
        assert len(result.stdout) == 240 * 480 * 4
        return result.stdout
    a, b = rgba(reference), rgba(imported)
    report = dict(total=len(a) // 4, changed=0, maxChannel=0, maxAlpha=0,
                  maxOpaque=0, overBlack=0, overWhite=0)
    for i in range(0, len(a), 4):
        left, right = a[i:i+4], b[i:i+4]
        if left == right:
            continue
        report["changed"] += 1
        delta = max(abs(x - y) for x, y in zip(left, right))
        if delta > report["maxChannel"]:
            report.update(maxChannel=delta, example=dict(x=i//4 % 240, y=i//960, a=list(left), b=list(right)))
        report["maxAlpha"] = max(report["maxAlpha"], abs(left[3] - right[3]))
        if left[3] == right[3] == 255:
            report["maxOpaque"] = max(report["maxOpaque"], delta)
        # Composite straight 8-bit PNG samples in encoded space, rounding once per channel.
        for x, y in zip(left[:3], right[:3]):
            u, v = (x*left[3]+127)//255, (y*right[3]+127)//255
            report["overBlack"] = max(report["overBlack"], abs(u-v))
            report["overWhite"] = max(report["overWhite"], abs((u-left[3]) - (v-right[3])))
    return report


def verify(args, output):
    package = str(args.model.resolve())
    x, y = args.axes
    poses = [{}, {x: args.x}, {x: args.x / 2}, {y: args.y}, {x: args.x, y: args.y},
             {x: args.x / 2, y: args.y / 2}, {x: args.x / 4, y: 3 * args.y / 4}]
    rows = []
    with session(args.core) as preview, session(args.core) as imported:
        preview("open", path=str(clip(output, x, args.x)))
        preview("live2d.model.attach", path=package, resourceGuid="res-guid")
        original = [preview("scene.geometry", values=pose)["parts"] for pose in poses[:4]]
        assert original[0] != original[1] and original[0] != original[3], "select two axes that move the model"
        x0, y0, x1, y1 = preview("bounds")["bounds"]
        h = 1.05 * max(2 * (x1 - x0), y1 - y0)
        bounds = [(x0 + x1 - h / 2) / 2, (y0 + y1 - h) / 2, (x0 + x1 + h / 2) / 2, (y0 + y1 + h) / 2]
        hashes = []
        for frame, index in [(0, 0), (5, 2), (10, 1)]:
            preview("live2d.animation.seek", sceneGuid="scene-guid", frame=frame)
            assert preview("scene.geometry")["parts"] == original[index], f"unexpected sample at frame {frame}"
            hashes.append(render(preview, output / f"preview-{frame}.png", bounds))
        assert len(set(hashes)) == 3, "preview did not produce three visibly distinct frames"
        print("Direct animation samples matched parameter poses at frames 0, 5 and 10", flush=True)

        options = dict(gridSubdivisions=args.subdivisions) if args.subdivisions else {}
        doc = imported("import.model3", path=package, combineAxes=not args.independent, **options)
        params = {param["name"]: param["uuid"] for param in doc["model"]["param"]}
        grids = doc["imported"]["runtime"]["baked"]["linkedGrids"]
        grid = next((g for g in grids if set(g["axes"]) == {x, y}), None)
        on_grid = {}
        if grid:
            binding = next(p for p in doc["model"]["param"] if p["uuid"] == grid["parameter"])
            for i, axis in enumerate(grid["axes"]):
                low, high = binding["min"][i], binding["max"][i]
                on_grid[axis] = [low + t * (high - low) for t in binding["axis_points"][i]]
        if args.sweep:
            assert grid, "the requested controls did not produce a linked grid"
            if args.subdivisions:
                assert grid["subdivisions"] == args.subdivisions, "requested density exceeds the available budget"
            def midpoints(points):
                return sorted(set(points + [(a + b) / 2 for a, b in zip(points, points[1:])]))
            xs, ys = midpoints(on_grid[x]), midpoints(on_grid[y])
            assert len(xs) * len(ys) <= 1024, "sweep exceeds 1024 poses"
            for vx, vy in itertools.product(xs, ys):
                if not any(p.get(x, 0) == vx and p.get(y, 0) == vy for p in poses):
                    poses.append({x: vx, y: vy})
        imported("save", path=str(output / "model.inx"), mark_saved=True)
        assert imported("open", path=str(output / "model.inx"))["model"] == doc["model"]
        for index, pose in enumerate(poses):
            values = {str(params[key]): [value, 0] for key, value in pose.items()}
            result = imported("scene.geometry", values=values)["parts"]
            # The animation is parked at its last frame. Override both controls for each later sample.
            reference = original[index] if index < len(original) else preview("scene.geometry", values=pose)["parts"]
            metrics = compare(reference, result)
            at_key = bool(grid) and all(pose.get(axis, 0) in on_grid[axis] for axis in (x, y))
            metrics["linkedKey"] = at_key
            if index in (0, 1, 3) or at_key:
                assert metrics["maxDisplacement"] <= 1e-5 and metrics["maxOpacity"] <= 1e-6
                assert metrics["orderMatches"] and metrics["maxZSort"] <= 1e-6
            if index in (0, 1, 2, 4, 6):
                if index <= 2:
                    frame = (0, 10, 5)[index]
                    source = output / f"preview-{frame}.png"
                    expected = hashes[frame // 5]
                else:
                    source = output / f"source-{index}.png"
                    expected = render(preview, source, bounds, values=pose)
                target = output / f"import-{index}.png"
                metrics["identicalPng"] = render(imported, target, bounds, values=values) == expected
                if args.pixels:
                    metrics["rgba"] = pixels(source, target)
                    if at_key:
                        assert metrics["rgba"]["changed"] == 0, "linked key rendered differently"
            rows.append(dict(pose=pose, **metrics))
            print(rows[-1], flush=True)
        report = dict(previewSha256=hashes, imported=doc["imported"]["runtime"], measurements=rows,
                      inxBytes=(output / "model.inx").stat().st_size)
        (output / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path, help="Local model3.json with two moving axes, both defaulting to zero.")
    parser.add_argument("--axes", nargs=2, default=["ParamAngleX", "ParamAngleY"])
    parser.add_argument("--x", type=float, default=30, help="Positive key of the first parameter.")
    parser.add_argument("--y", type=float, default=30, help="Positive key of the second parameter.")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--independent", action="store_true", help="Sample each axis separately.")
    modes.add_argument("--sweep", action="store_true", help="Check every linked key and each interval midpoint.")
    parser.add_argument("--subdivisions", type=int, choices=(1, 2, 4), help="Requested intervals per linked key span.")
    parser.add_argument("--pixels", action="store_true", help="Measure decoded RGBA differences with ImageMagick convert.")
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    parser.add_argument("--output", type=Path, help="New folder for the INX, synthetic clip, renders and measurements.")
    options = parser.parse_args()
    if options.independent and options.subdivisions:
        parser.error("--subdivisions requires linked axes")
    if options.output:
        options.output.mkdir(parents=True)
        verify(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-poses-") as directory:
            verify(options, Path(directory))
