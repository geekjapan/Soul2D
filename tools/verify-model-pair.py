#!/usr/bin/env python3
"""Compare matching local CMO3 and model3 source poses with Soul2D's two readers."""

import argparse
import hashlib
import json
import math
from pathlib import Path
import random
import runpy
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TOOLS = runpy.run_path(str(ROOT / "tools/verify-model-poses.py"))


def identify(parts, sources, drawables):
    """The source path uses source indices. The runtime path appends the drawables in file order."""
    if sources is None:
        ordered = sorted(parts, key=lambda p: p["id"])
        assert len(ordered) == len(drawables) and ordered[-1]["id"] - ordered[0]["id"] + 1 == len(ordered)
        ids = {}
        for part, slot in zip(ordered, drawables):
            assert len(part["vertices"]) == slot["vertices"]
            assert len(part["indices"]) == slot["triangles"] * 3
            ids[part["id"]] = slot["id"]
    else:
        ids = {i + 2: source["id"] for i, source in enumerate(sources)}
    return [dict(p, id=ids[p["id"]]) for p in parts]


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def verify(args, folder):
    authoring, package = args.cmo3.resolve(), args.model.resolve()
    report = dict(source=digest(authoring), manifest=digest(package), measurements=[])
    with TOOLS["session"](args.core) as source, TOOLS["session"](args.core) as runtime:
        document = source("open", path=str(authoring))
        model = document["model"]
        assert document["documentFormat"] == "live2d.cmo3"
        inspect = runtime("live2d.runtime.inspect", path=str(package))
        drawables = inspect["drawables"]
        parameters = inspect["parameters"]
        assert {p["id"] for p in parameters} == {p["id"] for p in model["parameters"]}
        assert len({d["id"] for d in drawables}) == len(drawables) > 0
        runtime("open", path=str(TOOLS["clip"](folder, parameters[0]["id"], 1)))
        runtime("live2d.model.attach", path=str(package), resourceGuid="res-guid")
        x0, y0, x1, y1 = runtime("bounds")["bounds"]
        h = 1.05 * max(2 * (x1 - x0), y1 - y0)
        bounds = [(x0 + x1 - h / 2) / 2, (y0 + y1 - h) / 2, (x0 + x1 + h / 2) / 2, (y0 + y1 + h) / 2]
        poses = [{}] + [{p["id"]: p[end]} for p in parameters for end in ("min", "max")]
        rng = random.Random(20261212)
        for _ in range(12):
            poses.append({p["id"]: rng.uniform(p["min"], p["max"]) for p in parameters})
        report.update(version=inspect["version"], parameters=len(parameters), drawables=len(drawables))
        for i, pose in enumerate(poses):
            authored = identify(source("scene.geometry", values=pose)["parts"], model["sources"], drawables)
            preview = identify(runtime("scene.geometry", values=pose)["parts"], None, drawables)
            assert {p["id"] for p in authored} == {d["id"] for d in drawables}
            metrics = TOOLS["compare"](authored, preview)
            assert math.isfinite(metrics["maxDisplacement"])
            if i in (0, 1, 2, len(poses) - 1):
                original, rendered = folder / f"source-{i}.png", folder / f"runtime-{i}.png"
                a = TOOLS["render"](source, original, bounds, values=pose)
                b = TOOLS["render"](runtime, rendered, bounds, values=pose)
                metrics.update(sourcePng=a, runtimePng=b)
                metrics["identicalPng"] = a == b
                if args.pixels:
                    metrics["rgba"] = TOOLS["pixels"](original, rendered)
            report["measurements"].append(dict(pose=pose, **metrics))
        assert digest(authoring) == report["source"] and digest(package) == report["manifest"]
    rows = report["measurements"]
    summary = {key: max(m[key] for m in rows) for key in ["maxDisplacement", "maxOpacity", "maxZSort"]}
    summary.update(orderDifferences=sum(not m["orderMatches"] for m in rows), poses=len(rows),
                   renderDifferences=[m.get("rgba", m["identicalPng"]) for m in rows if "identicalPng" in m])
    report["summary"] = summary
    (folder / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))
    if args.check_arch:
        assert len(rows) == 77 and len(drawables) == 29
        assert all(m["vertices"] == 3246 for m in rows)
        assert summary["maxDisplacement"] <= .02 and summary["maxOpacity"] <= .00001
        assert summary["orderDifferences"] == 0 and summary["maxZSort"] == 0
        for key in ("sourcePng", "runtimePng"):
            assert len({m[key] for m in rows if key in m}) == 4, f"{key} poses did not all change"
        if args.pixels:
            for row in rows:
                if "rgba" in row:
                    diff = row["rgba"]
                    assert diff["maxOpaque"] <= 1 and diff["maxAlpha"] <= 2, row
                    assert max(diff["overBlack"], diff["overWhite"]) <= 2, row


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cmo3", type=Path)
    parser.add_argument("model", type=Path, help="model3.json from the same model revision")
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    parser.add_argument("--pixels", action="store_true", help="Compare rendered RGBA samples using ImageMagick")
    parser.add_argument("--check-arch", action="store_true", help="Check CC0 Arch-chan geometry, order and render limits")
    parser.add_argument("--output", type=Path, help="New directory to keep measurements, images and clip")
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        verify(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-compare-") as directory:
            verify(options, Path(directory))
