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


def compare_physics(args, folder, bounds):
    """Reattach the archived and exported Arch-chan settings to both readers in fresh sessions."""
    physics = args.physics.resolve()
    original = digest(physics)
    if original != "80c0f805f02d42830c7ea9181e17f83cd719032f5b3feccb76169f558e11280d":
        raise ValueError("The physics control needs the documented Arch-chan physics3 file")
    exported = folder / "export.physics3.json"
    with TOOLS["session"](args.core) as source:
        source("open", path=str(args.cmo3.resolve()))
        document = source("live2d.physics3.export", path=str(exported))
    assert document == json.loads(exported.read_bytes()) == json.loads(physics.read_bytes())
    assert [document["Meta"][key] for key in
            ("PhysicsSettingCount", "TotalInputCount", "TotalOutputCount", "VertexCount")] == [3, 5, 4, 7]
    inputs = dict(ParamAngleZ=20, ParamAngleY=-20, ParamAngleX=30, ParamEyeBallX=1, ParamEyeBallY=-1)
    outputs = ("Hair1", "Hair2", "MouseX", "MouseY")
    samples = {}
    for reader in ("source", "runtime"):
        for label, path in (("original", physics), ("export", exported)):
            with TOOLS["session"](args.core) as call:
                if reader == "source":
                    before = call("open", path=str(args.cmo3.resolve()))
                else:
                    call("open", path=str(folder / "preview.can3"))
                    before = call("live2d.model.attach", path=str(args.model.resolve()), resourceGuid="res-guid")
                attached = call("live2d.physics.attach", path=str(path))
                assert len(attached["nativePhysics"]["groups"]) == 3
                for key, value in inputs.items():
                    state = call("live2d.parameter.set", parameterId=key, value=value)
                trace, images = [], {}
                for tick in range(31):
                    if tick:
                        state = call("live2d.physics.step", dt=1 / 60)
                    assert all(state["values"][key] == value for key, value in inputs.items())
                    trace.append([state["values"][name] for name in outputs])
                    if tick in (0, 5, 12, 30):
                        image = folder / f"physics-{reader}-{label}-{tick}.png"
                        images[tick] = TOOLS["render"](call, image, bounds)
                assert all(min(v) != max(v) for v in zip(*trace))
                assert len(set(images.values())) == len(images)
                reset = call("live2d.physics.reset")
                assert reset["values"] == (attached["values"] | inputs)
                assert all(reset[k] == before[k] for k in ("revision", "modified", "history"))
                assert TOOLS["render"](call, folder / f"physics-{reader}-{label}-reset.png", bounds) == images[0]
                samples[reader, label] = dict(outputs=trace, png=images)
        assert samples[reader, "original"] == samples[reader, "export"]
    assert samples["source", "original"]["outputs"] == samples["runtime", "original"]["outputs"]
    assert digest(physics) == original
    differences = []
    for tick in samples["source", "original"]["png"]:
        a, b = (folder / f"physics-{reader}-original-{tick}.png" for reader in ("source", "runtime"))
        diff = TOOLS["pixels"](a, b)
        assert diff["maxOpaque"] <= 1 and max(diff["maxAlpha"], diff["overBlack"], diff["overWhite"]) <= 2
        motion = [TOOLS["pixels"](folder / f"physics-{reader}-original-0.png", path)["changed"]
                  for reader, path in (("source", a), ("runtime", b))]
        assert all((count > 0) == (tick > 0) for count in motion)
        differences.append(dict(tick=tick, changedFromStart=motion, rgba=diff))
    return dict(inputs=inputs, outputs=outputs, timeStep=1 / 60, reference=original, exported=digest(exported),
                comparisons=differences,
                source=samples["source", "original"], runtime=samples["runtime", "original"])


def compare_projection(core, package, sources, rendered, folder, bounds):
    """Hold the atlas fixed and vary only positions, UVs and opacities on static copies."""
    result = []
    with tempfile.TemporaryDirectory(prefix="soul2d-poses-") as directory, TOOLS["session"](core) as probe:
        model = probe("import.model3", path=str(package), combineAxes=False)["model"]
        path = Path(directory) / "model.inx"
        probe("save", path=str(path), mark_saved=True)
        data = path.read_bytes()
        tail = data[12 + int.from_bytes(data[8:12], "big"):]
        assert tail.startswith(b"TEX_SECT")
        model.update(param=[], animations={})
        nodes = {n["uuid"]: n for n in model["nodes"]["children"]}
        assert len(nodes) == 29 and all(n["textures"][0] == 0 and not n["children"] for n in nodes.values())
        # Drop the editable arrays so the reader recreates them from each replacement mesh.
        for node in nodes.values():
            for key in ("vertices", "uvs", "indices"):
                node.pop(key, None)
        runtime_uvs = {key: n["mesh"]["uvs"] for key, n in nodes.items()}

        for i, (authored, runtime) in rendered.items():
            uvs = [sources[p["id"] - 2]["data"]["uvs"] for p in authored]
            max_uv = max(abs(u - v) for tex, part in zip(uvs, runtime, strict=True)
                         for u, v in zip(tex, runtime_uvs[part["id"]], strict=True))
            target = folder / f"source-{i}.png"
            swapped = folder / f"same-atlas-{i}.png"
            hashes = {}
            differences = {}
            for variant in ("source", "positions", "uvs", "positionsAndUvs"):
                positions = runtime if variant in ("positions", "positionsAndUvs") else authored
                runtime_mapping = variant in ("uvs", "positionsAndUvs")
                for opacity, levels in (("source", authored), ("runtime", runtime)):
                    for a, r, uv, position, level in zip(authored, runtime, uvs, positions, levels, strict=True):
                        node = nodes[r["id"]]
                        assert node["mesh"]["indices"] == a["indices"] == r["indices"]
                        assert a["zsort"] == r["zsort"]
                        node["zsort"] = a["zsort"]
                        node["opacity"] = level["opacity"]
                        node["mesh"]["verts"] = [v for p in position["vertices"] for v in p]
                        node["mesh"]["uvs"] = runtime_uvs[r["id"]] if runtime_mapping else uv
                    raw = json.dumps(model, allow_nan=False).encode()
                    path.write_bytes(b"TRNSRTS\0" + len(raw).to_bytes(4, "big") + raw + tail)
                    restored = probe("open", path=str(path))["model"]["nodes"]["children"]
                    assert all(n["mesh"] == nodes[n["uuid"]]["mesh"] for n in restored)
                    poses = probe("scene.geometry")["parts"]
                    assert [p["vertices"] for p in poses] == [p["vertices"] for p in positions]
                    assert [p["opacity"] for p in poses] == [p["opacity"] for p in levels]
                    image = folder / f"projection-{i}-{variant}-{opacity}.png"
                    value = TOOLS["render"](probe, image, bounds)
                    if opacity == "source":
                        hashes[variant] = value
                        differences[variant] = TOOLS["pixels"](target, image)
                    else:
                        assert value == hashes[variant], (i, variant, "opacity changed pixels")
            assert hashes["source"] == digest(target) and hashes["positionsAndUvs"] == digest(swapped)
            assert len(set(hashes.values())) == 4 and 0 < max_uv < 1e-7
            result.append(dict(index=i, maxUvDifference=max_uv, sha256=hashes, fromSource=differences))
    return result


def compare_atlas(args, source, runtime, sources, folder, bounds, rendered, rows):
    """Repeat the four runtime renders with the matching CC0 author's texture in an isolated copy."""
    # Pin this diagnostic to the exact files before using the independent fixture reader.
    package = args.model.resolve()
    cmo = args.cmo3.read_bytes()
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
        for i, (_, geometry) in rendered.items():
            pose = rows[i]["pose"]
            assert runtime("scene.geometry", values=pose)["parts"] == geometry
            path = folder / f"same-atlas-{i}.png"
            TOOLS["render"](runtime, path, bounds, values=pose)
            rows[i]["sameAtlas"] = TOOLS["pixels"](folder / f"source-{i}.png", path)
            rows[i]["textureOnly"] = TOOLS["pixels"](folder / f"runtime-{i}.png", path)
        projection = compare_projection(args.core, copy, sources, rendered, folder, bounds)
    return dict(runtimeTexture=hashlib.sha256(original).hexdigest(), sourceTexture=hashlib.sha256(replacement).hexdigest(),
                changedTexels=changed, changedAlpha=alpha, projection=projection,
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
            original_parts = source("scene.geometry", values=pose)["parts"]
            authored = identify(original_parts, model["sources"], drawables)
            geometry = runtime("scene.geometry", values=pose)["parts"]
            preview = identify(geometry, None, drawables)
            assert {p["id"] for p in authored} == {d["id"] for d in drawables}
            metrics = TOOLS["compare"](authored, preview)
            assert math.isfinite(metrics["maxDisplacement"])
            if i in (0, 1, 2, len(poses) - 1):
                if args.atlas_control:
                    captured_geometry[i] = original_parts, geometry
                original, rendered = folder / f"source-{i}.png", folder / f"runtime-{i}.png"
                a = TOOLS["render"](source, original, bounds, values=pose)
                b = TOOLS["render"](runtime, rendered, bounds, values=pose)
                metrics.update(sourcePng=a, runtimePng=b)
                metrics["identicalPng"] = a == b
                if args.pixels:
                    metrics["rgba"] = TOOLS["pixels"](original, rendered)
            report["measurements"].append(dict(pose=pose, **metrics))
        if args.atlas_control:
            report["atlasControl"] = compare_atlas(args, source, runtime, model["sources"], folder, bounds,
                                                   captured_geometry, report["measurements"])
        if args.physics:
            report["physics"] = compare_physics(args, folder, bounds)
            print("Matched the original and exported physics3 settings, 30 steps and reset in both readers")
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
        print("Atlas control", json.dumps({k: v for k, v in control.items() if k != "projection"}, indent=2))
        for result in control["projection"]:
            print("Pose", result["index"], "changed pixels",
                  {k: v["changed"] for k, v in result["fromSource"].items()})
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
    if not __debug__:
        raise RuntimeError("model comparisons require Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cmo3", type=Path)
    parser.add_argument("model", type=Path, help="model3.json from the same model revision")
    parser.add_argument("--core", type=Path, default=ROOT / "out/rust/debug/soul2d-core")
    parser.add_argument("--pixels", action="store_true", help="Compare rendered RGBA samples using ImageMagick")
    parser.add_argument("--check-arch", action="store_true", help="Check CC0 Arch-chan geometry, order and render limits")
    parser.add_argument("--atlas-control", action="store_true",
                        help="Isolate the Arch-chan texture, vertex position, UV and opacity differences")
    parser.add_argument("--physics", type=Path,
                        help="Compare the original Arch-chan physics3 file and the CMO3 export in both readers")
    parser.add_argument("--output", type=Path, help="New directory to keep measurements, images and clip")
    options = parser.parse_args()
    if (options.atlas_control or options.physics) and not (options.pixels and options.check_arch):
        parser.error("--atlas-control and --physics require --check-arch and --pixels")
    if options.output:
        options.output.mkdir(parents=True)
        verify(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-compare-") as directory:
            verify(options, Path(directory))
