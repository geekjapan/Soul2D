#!/usr/bin/env python3
"""Compare matching local CMO3 and model3 source poses with Soul2D's two readers."""

import argparse
import base64
import hashlib
import json
import math
from pathlib import Path
import random
import runpy
import shutil
import subprocess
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


def preview_texture(call):
    stored = call("texture.get", slot=0)
    assert (stored["width"], stored["height"], stored["format"]) == (2048, 2048, "png")
    return base64.b64decode(stored["base64"], validate=True)


def texels(png):
    rgba = subprocess.run(["convert", "png:-", "-depth", "8", "RGBA:-"], input=png,
                          capture_output=True, check=True, timeout=30).stdout
    assert len(rgba) == 2048*2048*4
    return rgba


def compare_atlas(source, runtime, authoring, package, folder, bounds, rendered, rows):
    """Repeat the four runtime renders with the matching CC0 author's texture in an isolated copy."""
    # Pin this diagnostic to the exact files before using the independent fixture reader.
    cmo = authoring.read_bytes()
    manifest = package.read_bytes()
    if (hashlib.sha256(cmo).hexdigest() != "51510240865288eb1b98cdb0db91b63394321895bc44679de7c685b22a4406cc"
            or hashlib.sha256(manifest).hexdigest() != "5c81770840211eeff4d80312a1a77a8bdb707a3ab15c14d14b1453c93082c14c"):
        raise ValueError("The atlas control needs the documented Arch-chan source and manifest")
    atlas = Path("Arch Chan Model0.2048/texture_00.png")
    moc = "Arch Chan Model0.moc3"
    if (digest(package.parent / moc) != "edd79490147c4920d16dc7c80dffe3fc998db0e599c9024c884fd9d4e1041f9b"
            or digest(package.parent / atlas) != "83ada01290c90713c7b6eb7f038f513756acb7156282aeeb6e997f565dfbc246"):
        raise ValueError("The atlas control needs the original Arch-chan runtime model and texture")
    entries, _ = runpy.run_path(str(ROOT / "tools/verify-caff-authoring.py"))["decode"](cmo)
    image, = (entry[-1] for entry in entries if entry[0][0] == "imageFileBuf_28.png")
    original, replacement = preview_texture(runtime), preview_texture(source)
    a, b = texels(original), texels(replacement)
    changed = sum(x != y for x, y in zip(memoryview(a).cast("I"), memoryview(b).cast("I")))
    alpha = sum(x != y for x, y in zip(a[3::4], b[3::4]))
    assert changed >= alpha > 0
    with tempfile.TemporaryDirectory(prefix="soul2d-arch-") as directory:
        root = Path(directory)
        for name in (moc, "Arch Chan Model0.physics3.json", "Arch Chan Model0.cdi3.json", "Mouse.exp3.json"):
            shutil.copyfile(package.parent / name, root / name)
        (root / atlas.parent).mkdir()
        (root / atlas).write_bytes(image)
        copy = root / "arch chan model0.model3.json"
        copy.write_bytes(manifest)
        runtime("live2d.model.attach", path=str(copy), resourceGuid="res-guid")
        assert preview_texture(runtime) == replacement
        for i, geometry in rendered.items():
            pose = rows[i]["pose"]
            assert runtime("scene.geometry", values=pose)["parts"] == geometry
            path = folder / f"same-atlas-{i}.png"
            TOOLS["render"](runtime, path, bounds, values=pose)
            rows[i]["sameAtlas"] = TOOLS["pixels"](folder / f"source-{i}.png", path)
            rows[i]["textureOnly"] = TOOLS["pixels"](folder / f"runtime-{i}.png", path)
    return dict(runtimeTexture=hashlib.sha256(original).hexdigest(), sourceTexture=hashlib.sha256(replacement).hexdigest(),
                changedTexels=changed, changedAlpha=alpha,
                sameAtlas=[rows[i]["sameAtlas"] for i in rendered],
                textureOnly=[rows[i]["textureOnly"] for i in rendered])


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
        captured_geometry = {}
        for i, pose in enumerate(poses):
            authored = identify(source("scene.geometry", values=pose)["parts"], model["sources"], drawables)
            geometry = runtime("scene.geometry", values=pose)["parts"]
            preview = identify(geometry, None, drawables)
            assert {p["id"] for p in authored} == {d["id"] for d in drawables}
            metrics = TOOLS["compare"](authored, preview)
            assert math.isfinite(metrics["maxDisplacement"])
            if i in (0, 1, 2, len(poses) - 1):
                if args.atlas_control:
                    captured_geometry[i] = geometry
                original, rendered = folder / f"source-{i}.png", folder / f"runtime-{i}.png"
                a = TOOLS["render"](source, original, bounds, values=pose)
                b = TOOLS["render"](runtime, rendered, bounds, values=pose)
                metrics.update(sourcePng=a, runtimePng=b)
                metrics["identicalPng"] = a == b
                if args.pixels:
                    metrics["rgba"] = TOOLS["pixels"](original, rendered)
            report["measurements"].append(dict(pose=pose, **metrics))
        if args.atlas_control:
            report["atlasControl"] = compare_atlas(source, runtime, authoring, package, folder, bounds,
                                                   captured_geometry, report["measurements"])
        assert digest(authoring) == report["source"] and digest(package) == report["manifest"]
    rows = report["measurements"]
    summary = {key: max(m[key] for m in rows) for key in ["maxDisplacement", "maxOpacity", "maxZSort"]}
    summary.update(orderDifferences=sum(not m["orderMatches"] for m in rows), poses=len(rows),
                   renderDifferences=[m.get("rgba", m["identicalPng"]) for m in rows if "identicalPng" in m])
    report["summary"] = summary
    (folder / "report.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(summary, indent=2))
    if args.atlas_control:
        control = report["atlasControl"]
        print("Atlas control", json.dumps(control, indent=2))
        assert len(control["sameAtlas"]) == 4
        assert all(diff["maxChannel"] <= 1 for diff in control["sameAtlas"])
        assert all(diff["changed"] > 0 for diff in control["textureOnly"])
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
    parser.add_argument("--atlas-control", action="store_true",
                        help="Repeat the Arch-chan renders with the source texture and unchanged runtime geometry")
    parser.add_argument("--output", type=Path, help="New directory to keep measurements, images and clip")
    options = parser.parse_args()
    if options.atlas_control and not (options.pixels and options.check_arch):
        parser.error("--atlas-control requires --check-arch and --pixels")
    if options.output:
        options.output.mkdir(parents=True)
        verify(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-compare-") as directory:
            verify(options, Path(directory))
