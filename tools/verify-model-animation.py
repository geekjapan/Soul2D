#!/usr/bin/env python3
"""Build the same clip against a local CC0 Arch-chan runtime package or CMO3 and verify its INX over MCP."""

import argparse
import contextlib
import hashlib
import json
from pathlib import Path
import runpy
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "out/rust/debug"
mcp = runpy.run_path(str(ROOT / "tools/verify-acp-agent.py"))
poses = runpy.run_path(str(ROOT / "tools/verify-model-poses.py"))
model = runpy.run_path(str(ROOT / "tools/verify-model-workflow.py"))
FRAMES = range(17)
RENDERS = (0, 4, 8, 12, 16)
CHANNELS = (("ParamAngleX", -30, 30), ("ParamAngleY", 30, -30), ("Eyes", 1, .5))


def build(client, manifest, project):
    def edit(tool, **args):
        rev = mcp["snapshot"](client)["revision"]
        result = client.call("live2d_animation_" + tool, dict(expectedRevision=rev, **args))
        assert result["revision"] == rev + 1
        return result

    create = edit("create", name="Turn", fps=24, durationFrames=len(FRAMES))
    scene = create["sceneGuid"]
    linked = edit("resource_add", modelPath=manifest)
    guid = linked["resourceGuid"]
    track = edit("track_add", sceneGuid=scene, resourceGuid=guid, name="Face")
    target = dict(sceneGuid=scene, trackGuid=track["trackGuid"])
    attach = dict(path=manifest, resourceGuid=guid)
    link = client.call("live2d_model_attach", attach)["nativePlayback"]
    runtime = manifest.lower().endswith(".model3.json")
    if runtime:
        assert "Eyes" in {p["id"] for p in link["runtimeParts"]}
    else:
        assert "runtimeParts" not in link
    for name, start, end in CHANNELS:
        parameter = name.startswith("Param")
        channel = dict(parameterId=name) if parameter else dict(partId=name)
        curve = ("live2dParam_" if parameter else "live2DPartsOpacity_") + name
        if runtime:
            channel["expectedAttachmentId"] = link["attachmentId"]
        edit("curve_add", modelPath=manifest, **target, **channel)
        for frame, value in ((0, start), (16, end)):
            last = edit("key_add", **target, curveId=curve, anchorFrame=frame, value=value, type="LINEAR")
    client.call("undo")
    assert mcp["snapshot"](client)["model"] != last["model"]
    client.call("redo")
    assert mcp["snapshot"](client)["model"] == last["model"]
    client.call("save", dict(path=str(project)))
    print("Saved two parameters and Part opacity in a new animation project", flush=True)
    return scene, attach, last["model"]


def measure(args, output):
    def session():
        return contextlib.closing(mcp["Core"](args.core, args.njc))

    package = str(args.model.resolve())
    manifest = Path(package).read_bytes()
    project, copy = output / "turn.can3", output / "turn.inx"
    with session() as client:
        scene, attach, expected = build(client, package, project)
    eyes, = expected["scenes"][0]["tracks"][0]["partOpacityCurves"]
    assert eyes["partId"] == "Eyes" and eyes["partGuid"]
    saved = project.read_bytes()
    originals, hashes = {}, {}
    with session() as client:
        opened = client.call("open", dict(path=str(project)))
        assert opened["model"] == expected and opened["nativePlayback"]["modelPath"] is None
        client.call("live2d_animation_bindings", dict(modelPath=package, resourceGuid=attach["resourceGuid"]))
        playback = client.call("live2d_model_attach", attach)["nativePlayback"]
        x0, y0, x1, y1 = client.call("bounds")["bounds"]
        h = 1.05 * max(2 * (x1 - x0), y1 - y0)
        bounds = [(x0 + x1 - h / 2) / 2, (y0 + y1 - h) / 2, (x0 + x1 + h / 2) / 2, (y0 + y1 + h) / 2]
        for frame in FRAMES:
            sample = client.call("live2d_animation_seek", dict(sceneGuid=scene, frame=frame, compact=True))
            assert set(sample) == {"revision", "documentFormat", "values", "nativePlayback"}
            for channel, start, end in CHANNELS:
                value = start + (end - start) * frame / 16
                if channel == "Eyes":
                    assert sample["nativePlayback"]["active"]["partOpacities"][eyes["partGuid"]] == value
                else:
                    assert sample["values"][channel] == value
            originals[frame] = client.call("scene_geometry")["parts"]
            if frame in RENDERS:
                hashes[frame] = model["draw"](client, output / f"source-{frame}.png", bounds, (240, 480))
        assert len(set(hashes.values())) == len(RENDERS)
        before = mcp["snapshot"](client)
        options = dict(expectedRevision=before["revision"], expectedAttachmentId=playback["attachmentId"],
                       resourceGuid=attach["resourceGuid"], combineAxes=True, gridSubdivisions=4)
        report = client.call("live2d_convert_inx", options)
        kind = "CMO3" if package.lower().endswith(".cmo3") else "model3"
        assert report["animations"]["direction"] == kind + "+CAN3 -> INX"
        assert report["animations"]["resourceGuid"] == attach["resourceGuid"]
        assert report["animations"]["keyframes"] == 51
        assert report["animations"]["skippedScenes"] == []
        losses = report["animations"]["notConverted"]
        assert losses["otherModelTracks"] == []
        assert losses["unboundLegacyPartCurves"] == losses["unboundUnderscorePartCurves"] == []
        assert losses["sceneSettings"] == [dict(sceneGuid=scene, sceneName="Turn", loop=False, tag=None)]
        assert report["animations"]["lanes"] == 3 and report["animations"]["partOpacityLanes"] == 1
        assert report["notConverted"]["physics"] and not report["notConverted"]["can3Animations"]
        if kind == "model3":
            assert set(report["notConverted"]["runtimeReferences"]) == {"DisplayInfo", "Expressions", "Physics"}
        assert not copy.exists()
        assert client.call("live2d_convert_inx", dict(path=str(copy), **options)) == dict(report, path=str(copy))
        assert mcp["snapshot"](client) == before and project.read_bytes() == saved
        assert Path(package).read_bytes() == manifest
        print("Converted the explicitly attached", kind, "and the active clip", flush=True)

    rows = []
    with session() as client:
        doc = client.call("open", dict(path=str(copy)))
        animation = doc["model"]["animations"]["Turn"]
        assert animation["length"] == len(FRAMES) and abs(animation["timestep"] - 1 / 24) < 1e-7
        assert len(animation["lanes"]) == 3
        start = client.call("animation_seek", dict(name="Turn", frame=0, compact=True))
        advanced = client.call("animation_advance", dict(dt=8 * animation["timestep"], compact=True))
        assert advanced == client.call("animation_seek", dict(name="Turn", frame=8, compact=True))
        assert advanced["values"] != start["values"] and advanced["revision"] == doc["revision"]
        assert set(advanced) == {"documentFormat", "revision", "values", "animation"}
        for frame in FRAMES:
            state = client.call("animation_seek", dict(name="Turn", frame=frame, compact=True))
            assert state["animation"] == {"name": "Turn", "frame": frame} and "model" not in state
            parts = client.call("scene_geometry")["parts"]
            row = dict(frame=frame, **poses["compare"](originals[frame], parts))
            if frame in RENDERS:
                result = output / f"copy-{frame}.png"
                row["identicalPng"] = hashes[frame] == model["draw"](client, result, bounds, (240, 480))
                if args.pixels:
                    row["rgba"] = poses["pixels"](output / f"source-{frame}.png", result)
            rows.append(row)
    data = dict(source=hashlib.sha256(manifest).hexdigest(), report=report, frames=rows)
    (output / "report.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    for row in rows:
        print(row)
    assert all(r["orderMatches"] and r["maxZSort"] == 0 and r["maxOpacity"] <= 1e-6 for r in rows)
    assert all(r["parts"] == 29 and r["vertices"] == 3246 for r in rows)
    assert max(r["maxDisplacement"] for r in rows[::2]) <= 1e-5
    assert max(r["maxDisplacement"] for r in rows) < 0.624
    assert all(r["identicalPng"] for r in rows if r["frame"] in RENDERS)
    if args.pixels:
        assert all(r["rgba"]["changed"] == 0 for r in rows if r["frame"] in RENDERS)
    print("PASS")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model", type=Path, help="arch chan model0.model3.json with its package, or Arch Chan Model0.cmo3")
    parser.add_argument("--core", type=Path, default=BIN / "soul2d-core")
    parser.add_argument("--njc", type=Path, default=BIN / "njc")
    parser.add_argument("--output", type=Path, help="New directory for the two projects, PNGs and report")
    parser.add_argument("--pixels", action="store_true", help="Compare decoded pixels with ImageMagick")
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        measure(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-animation-") as directory:
            measure(options, Path(directory))
