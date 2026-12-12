#!/usr/bin/env python3
"""Exercise model creation, motion and persistence through a private Soul2D HTTP host and njc."""

import argparse
import contextlib
import hashlib
import json
import runpy
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "out/rust/debug"
agent = runpy.run_path(str(ROOT / "tools/verify-acp-agent.py"))
encode_psd = runpy.run_path(str(ROOT / "tools/verify-rust-core.py"))["encode_minimal_psd"]
decode_png = runpy.run_path(str(ROOT / "tools/verify-part-split.py"))["decode_png"]
snapshot, tree = agent["snapshot"], agent["tree"]


def fixture(path):
    """Each distinct region has its own local mesh bounds and two independent axes of symmetry."""
    ink, teal, cream, rose = (40, 40, 74), (30, 145, 163), (255, 222, 188), (186, 61, 89)
    layers = []

    def oval(name, box, fill, rim=ink, thickness=2):
        left, top, w, h = box
        pixels = bytearray()
        for j in range(h):
            for i in range(w):
                x, y = 2 * i - w + 1, 2 * j - h + 1
                if (x / w)**2 + (y / h)**2 > 1:
                    pixels.extend([0] * 4)
                else:
                    inside = (x / (w - 2 * thickness))**2 + (y / (h - 2 * thickness))**2 <= 1
                    pixels.extend([*(fill if inside else rim), 255])
        layers.append((name, bytes(pixels), box))

    oval("Back Hair", (13, 5, 102, 126), (58, 66, 117))
    oval("Body", (14, 96, 100, 64), teal)
    oval("Neck", (52, 85, 24, 35), cream)
    oval("Face", (22, 14, 84, 90), cream)
    oval("Eye L", (34, 52, 14, 20), ink)
    oval("Eye R", (80, 52, 14, 20), ink)
    oval("Mouth", (57, 82, 14, 8), rose, thickness=1)
    oval("Front Hair", (24, 9, 80, 32), (58, 66, 117))
    path.write_bytes(encode_psd(128, 160, layers))
    expected = bytearray(128 * 160 * 4)
    for _, pixels, (left, top, width, height) in layers:
        for i in range(width * height):
            if pixels[4 * i + 3]:
                offset = 4 * (128 * (top + i // width) + left + i % width)
                expected[offset:offset + 4] = pixels[4 * i:4 * i + 4]
    return {name: box for name, _, box in layers}, expected


def part_ids(model):
    return {node["name"]: node["uuid"] for node in tree(model["nodes"]) if node["type"] == "Part"}


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def draw(client, path, bounds=(-64, -80, 64, 80), size=(256, 320), **options):
    client.call("render", dict(width=size[0], height=size[1], bounds=bounds, path=str(path), **options))
    assert path.read_bytes()[:8] == agent["PNG_SIGNATURE"]
    return sha256(path)


def create(client, output):
    source = output / "layers.psd"
    boxes, pixels = fixture(source)
    digest = sha256(source)
    doc = client.call("import_psd", {"path": str(source), "keepStructure": True})
    assert doc["model"] == snapshot(client)["model"]
    ids = part_ids(doc["model"])
    assert set(ids) == set(boxes), list(ids)
    assert doc["imported"]["textures"] == len(boxes)
    print("Imported", ids, flush=True)
    original = draw(client, output / "layers.png", size=(128, 160))
    width, height, actual = decode_png((output / "layers.png").read_bytes())
    assert (width, height) == (128, 160)
    assert actual == pixels, f"{sum(a != b for a, b in zip(actual, pixels))} unexpected color or alpha samples"
    for name in ("Face", "Front Hair", "Body"):
        client.call("automesh_generate", {"id": ids[name], "algorithm": "grid", "x_segments": 6, "y_segments": 6})
    meshed = snapshot(client)["model"]
    for node in tree(meshed["nodes"]):
        if node.get("name") in ("Face", "Front Hair", "Body"):
            assert len(node["mesh"]["verts"]) > 8
    generated = client.call("deformer_generate_humanoid", {"roles": {name: [uid] for name, uid in ids.items()}})
    rigged = snapshot(client)["model"]
    nodes = {node["name"]: node for node in tree(rigged["nodes"])}
    assert set(ids.values()) == set(part_ids(rigged).values())
    for name, uid in ids.items():
        warp = nodes["Warp " + name]
        assert warp["type"] == "GridDeformer" and uid in [n["uuid"] for n in warp["children"]]
    print("Rigged", generated.get("notGenerated"), flush=True)
    client.call("undo")
    assert snapshot(client)["model"] == meshed
    client.call("redo")
    assert snapshot(client)["model"] == rigged
    assert draw(client, output / "rigged.png", size=(128, 160)) == original

    client.call("parameter_create_standard")
    params = {param["name"]: param["uuid"] for param in snapshot(client)["model"]["param"]}
    face = params["ParamAngleX"]
    hair = params["ParamHairFront"]
    for role, tool, parameter, options in [
        ("Face", "deformer_generate_face_turn", face, {"axis": "x"}),
        ("Front Hair", "deformer_generate_sway", hair, {"horizontal": 0.3}),
    ]:
        client.call(tool, {"nodes": [nodes["Warp " + role]["uuid"]], "parameter": parameter,
                           "replaceKeys": True, **options})

    name = "Turn"
    client.call("animation_create", {"name": name})
    client.call("animation_set", {"name": name, "length": 25, "timestep": 1 / 24})
    for parameter, amount in [(face, 30), (hair, -1)]:
        for frame, value in [(0, -amount), (12, amount), (24, -amount)]:
            client.call("animation_key_set", {"name": name, "axis": 0, "parameter": parameter,
                                               "frame": frame, "value": value, "interpolation": "Linear"})
    client.call("node_create", {"className": "Camera", "name": "Portrait"})
    camera = next(n for n in tree(snapshot(client)["model"]["nodes"]) if n["name"] == "Portrait")
    client.call("node_property_set", {"id": camera["uuid"], "property": "viewport", "value": [144, 176]})
    assert sha256(source) == digest
    saved = output / "model.inx"
    client.call("save", {"path": str(saved), "mark_saved": True})
    doc = snapshot(client)["model"]
    source.rename(output / "detached.psd")
    assert sha256(output / "detached.psd") == digest
    print("Saved", saved, flush=True)
    return doc, original


def playback(client, output, prefix):
    hashes = []
    for frame in (0, 6, 12, 24):
        client.call("animation_seek", {"name": "Turn", "frame": frame})
        hashes.append(draw(client, output / f"{prefix}-{frame}.png"))
    assert hashes[0] == hashes[-1] and len(set(hashes)) == 3, hashes
    return hashes


def run(args, output):
    core = agent["Core"]
    with contextlib.closing(core(args.core, args.njc)) as client:
        model, original = create(client, output)
        expected = playback(client, output, "pose")
    with contextlib.closing(core(args.core, args.njc)) as client:
        client.call("open", {"path": str(output / "model.inx")})
        assert snapshot(client)["model"] == model
        assert playback(client, output, "reopened") == expected
        client.call("animation_seek", {"name": "Turn", "frame": 6})
        assert draw(client, output / "neutral.png", size=(128, 160)) == original
        path = output / "turn.gif"
        saved = client.call("export_gif", {"animation": "Turn", "camera": "Portrait", "framerate": 24,
                                          "path": str(path), "transparency": True})
        assert (saved["width"], saved["height"], saved["frames"]) == (144, 176, 25), saved
        assert path.read_bytes().startswith(b"GIF89a")
        assert snapshot(client)["model"] == model
    print(json.dumps({"sourceRender": original, "poses": expected}, indent=2))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, default=BIN / "soul2d-core")
    parser.add_argument("--njc", type=Path, default=BIN / "njc")
    parser.add_argument("--output", type=Path, help="Create a new directory and retain the project and renders.")
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        run(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-workflow-") as directory:
            run(options, Path(directory))
