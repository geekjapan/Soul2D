#!/usr/bin/env python3
"""Compare Soul2D runtime preview with its editable import on a local model3 package."""

import argparse
import contextlib
import hashlib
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


def verify(args, output):
    package = str(args.model.resolve())
    x, y = args.axes
    poses = [{}, {x: args.x}, {x: args.x / 2}, {y: args.y}, {x: args.x, y: args.y},
             {x: args.x / 2, y: args.y / 2}]
    rows = []
    with session(args.core) as preview, session(args.core) as imported:
        preview("open", path=str(clip(output, x, args.x)))
        preview("live2d.model.attach", path=package, resourceGuid="res-guid")
        original = [preview("scene.geometry", values=pose)["parts"] for pose in poses]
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

        doc = imported("import.model3", path=package)
        params = {param["name"]: param["uuid"] for param in doc["model"]["param"]}
        imported("save", path=str(output / "model.inx"), mark_saved=True)
        assert imported("open", path=str(output / "model.inx"))["model"] == doc["model"]
        for index, pose in enumerate(poses):
            values = {str(params[key]): [value, 0] for key, value in pose.items()}
            result = imported("scene.geometry", values=values)["parts"]
            metrics = compare(original[index], result)
            if index <= 1:
                assert metrics["maxDisplacement"] <= 1e-5 and metrics["maxOpacity"] <= 1e-6
                assert metrics["orderMatches"] and metrics["maxZSort"] <= 1e-6
            if index in (0, 2, 1):
                digest = render(imported, output / f"import-{index}.png", bounds, values=values)
                metrics["identicalPng"] = digest == hashes[(0, 2, 1).index(index)]
            rows.append(dict(pose=pose, **metrics))
            print(rows[-1], flush=True)
        report = dict(previewSha256=hashes, imported=doc["imported"]["runtime"], measurements=rows)
        (output / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path, help="Local model3.json with two moving axes, both defaulting to zero.")
    parser.add_argument("--axes", nargs=2, default=["ParamAngleX", "ParamAngleY"])
    parser.add_argument("--x", type=float, default=30, help="Positive key of the first parameter.")
    parser.add_argument("--y", type=float, default=30, help="Positive key of the second parameter.")
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    parser.add_argument("--output", type=Path, help="New folder for the INX, synthetic clip, renders and measurements.")
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        verify(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-poses-") as directory:
            verify(options, Path(directory))
