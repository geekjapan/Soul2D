#!/usr/bin/env python3
"""Check INX brush construction, posing, clipping and independent reopen over a private MCP session."""

import argparse
import contextlib
import json
import runpy
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
workflow = runpy.run_path(str(ROOT / "tools/verify-model-workflow.py"))
agent = workflow["agent"]
snapshot, draw, decode = (workflow[name] for name in ("snapshot", "draw", "decode_png"))
BIN = workflow["BIN"]
BOUNDS = (-16, -16, 16, 16)


def point(x, y, width, color=(1, 1, 1), opacity=1):
    return {"position": [x, y], "width": width, "color": list(color), "opacity": opacity}


def line(y, width, color=(1, 1, 1), opacity=1):
    return [point(x, y, width, color, opacity) for x in (-12, 12)]


def frame(client, output, name, **options):
    path = output / (name + ".png")
    digest = draw(client, path, bounds=BOUNDS, size=(128, 128), **options)
    w, h, rgba = decode(path.read_bytes())
    assert (w, h) == (128, 128)

    def pixel(x, y):
        i = ((y+16)*4*w + (x+16)*4)*4
        return tuple(rgba[i:i+4])

    return digest, pixel


def create(client, output):
    client.call("new")

    def refuse(tool, **args):
        before = snapshot(client)
        args.setdefault("expectedRevision", before["revision"])
        try:
            client.call(tool, args)
        except RuntimeError:
            pass
        else:
            raise AssertionError(f"invalid {tool} succeeded")
        assert snapshot(client) == before

    def edit(name_, changed=True, **args):
        before = snapshot(client)
        rev = before["revision"]
        refuse(name_, expectedRevision=rev-1, **args)
        result = client.call(name_, dict(expectedRevision=rev, **args))
        after = snapshot(client)
        if changed:
            assert after["revision"] == rev+1 and after["model"] != before["model"], name_
        else:
            assert before == after, name_
        return result

    red = line(0, 4, (1, 0, 0))
    blue = line(8, 8, (0, 0, 1), .5)
    param = edit("parameter_create", name="Ink", dimensions=1)["uuid"]
    before = snapshot(client)["model"]
    stroke = edit("stroke_create", name="Ribbon", points=red, brush={"name": "Pen"})["node"]
    model = snapshot(client)["model"]
    assert client.call("undo")["model"] == before
    assert client.call("redo")["model"] == model
    assert client.call("stroke_read", {"node": stroke})["stroke"]["points"] == red
    assert "soul2dStroke" in json.dumps(client.read(f"resource://soul2d/resources/{stroke}"))
    refused = [
        {"points": [red[0]]}, {"points": [red[0], red[0]]}, {"points": line(0, 1, opacity=2)},
        {"brush": {"widthScale": -1}}, {"texture": 4200}, {"parameter": 9999}, {"trace": {"slot": 0}},
        {"brush": {"unknown": True}}, {"imagePath": str(output / "absent.png")},
        {"parameter": param, "keys": [{"value": 0, "points": blue}]},
        {"parameter": param, "keys": [{"value": 1, "points": blue + [point(3, 2, 4)]}]},
    ]
    for args in refused:
        refuse("stroke_edit", node=stroke, **args)
    edit("stroke_edit", changed=False, node=stroke, points=red)
    edit("stroke_edit", node=stroke, parameter=param, keys=[{"value": 1, "points": blue}])
    refuse("parameter_delete", id=param)
    midway = client.call("stroke_read", {"node": stroke, "value": .5})
    assert midway["sample"] == line(4, 6, (.5, 0, .5), .75), midway["sample"]
    values = {str(param): [.5, 0]}
    _, base = frame(client, output, "base")
    assert base(0, 0) == (255, 0, 0, 255) and base(0, 3)[3] == 0
    middle, pixel = frame(client, output, "middle", values=values)
    assert pixel(0, 0)[3] == 0 and pixel(0, 7)[3] == 0
    assert all(abs(a-b) <= 1 for a, b in zip(pixel(0, 4), (128, 0, 128, 191))), pixel(0, 4)
    packet = client.call("render_packet", {"values": values})
    assert any("vertexColors" in row for row in packet["draws"])
    edit("animation_create", name="Ink")
    edit("animation_set", name="Ink", length=13)
    for index, amount in [(0, 0), (12, 1)]:
        edit("animation_key_set", name="Ink", axis=0, parameter=param,
             frame=index, value=amount, interpolation="Linear")
    client.call("animation_seek", {"name": "Ink", "frame": 6})
    assert client.call("stroke_read", {"node": stroke})["sample"] == midway["sample"]
    assert frame(client, output, "timeline")[0] == middle
    client.call("animation_reset")
    edit("animation_form_key", name="Ink", frame=6, node=stroke, delta=[4, 0])
    refuse("stroke_edit", node=stroke, brush={"roundCaps": True})
    client.call("animation_seek", {"name": "Ink", "frame": 6})
    shifted, translated = frame(client, output, "timeline-form")
    assert shifted != middle and translated(-10, 4)[3] == 0 and translated(14, 4)[3] == 191
    client.call("animation_reset")
    edit("animation_delete", name="Ink")
    edit("stroke_edit", node=stroke, interpolation="Stepped")
    assert client.call("stroke_read", {"node": stroke, "value": .75})["sample"] == red
    edit("stroke_edit", node=stroke, interpolation="Smooth")
    assert client.call("stroke_read", {"node": stroke, "value": .25})["sample"][0]["width"] == 4.625
    edit("stroke_edit", node=stroke, interpolation="Linear", parameter=None, keys=[],
         points=[point(-12, 0, 4, (1, 0, 0)), point(12, 0, 4, (0, 0, 1), 0)])
    _, gradient = frame(client, output, "gradient")
    for x in (-10, -4, 0, 6, 10):
        t = (x + .125 + 12) / 24
        expected = [round(255*(1-t)), 0, round(255*t), round(255*(1-t))]
        assert all(abs(a-b) <= 1 for a, b in zip(gradient(x, 0), expected)), (gradient(x, 0), expected)
    image = output / "brush.png"
    agent["write_png"](image, 24, 6, (25, 160, 90, 255))
    edit("stroke_edit", node=stroke, imagePath=str(image), points=line(0, 6),
         brush={"widthScale": 2, "imageScale": [.5, 1]})
    _, resized = frame(client, output, "resized")
    assert resized(0, 5) == (25, 160, 90, 255) and resized(0, 7)[3] == resized(7, 0)[3] == 0
    texture = client.call("stroke_read", {"node": stroke})["texture"]
    mask = edit("stroke_create", name="Traced", trace={"slot": texture, "samples": 6})["node"]
    traced = client.call("stroke_read", {"node": mask})["sample"]
    assert traced == [point(x, 0, 6) for x in (-10, -6, -2, 2, 6, 10)], traced
    edit("stroke_edit", node=mask, points=[point(0, -8, 6), point(0, 8, 6)])
    edit("node_enabled_set", id=mask, enabled=False)
    edit("node_mask_edit", id=stroke, action="add", source=mask, mode="Mask")
    _, clipped = frame(client, output, "masked")
    assert clipped(0, 0) == resized(0, 0) and clipped(4, 0)[3] == 0
    edit("node_mask_edit", id=stroke, action="mode", source=mask, mode="DodgeMask")
    _, inverted = frame(client, output, "inverted")
    assert inverted(0, 0)[3] == 0 and inverted(4, 0) == resized(4, 0)
    edit("stroke_edit", node=mask, points=[point(0, -8, 6), point(0, 8, 6, opacity=0)])
    _, faded = frame(client, output, "alpha-mask")
    assert faded(0, -4)[3] == 0 and faded(0, 4)[3] == 255
    edit("stroke_edit", node=stroke, texture=None, brush={"smooth": True, "imageScale": [1, 1],
         "widthScale": 1, "roundCaps": True}, points=red, parameter=param, keys=[{"value": 1, "points": blue}])
    edit("stroke_edit", node=stroke, texture=texture)
    model = snapshot(client)["model"]
    hashes = [frame(client, output, "pose-" + str(i), values=pose)[0] for i, pose in enumerate([{}, values])]
    assert hashes[0] != hashes[1]
    client.call("save", {"path": str(output / "stroke.inx")})
    image.rename(output / "brush.detached")
    return model, hashes, stroke, values


def verify_composed_strokes(client, output):
    client.call("new")

    def edit(tool, **args):
        return client.call(tool, dict(expectedRevision=snapshot(client)["revision"], **args))

    driver = edit("parameter_create", name="Driver", dimensions=1)["uuid"]
    param = edit("parameter_create", name="Ink", dimensions=1)["uuid"]
    base, raised = line(0, 8), line(8, 8)
    node = edit("stroke_create", name="Pen", points=base, parameter=param,
                keys=[{"value": 1, "points": raised}])["node"]
    edit("parameter_link", id=driver, target=param)
    client.call("value_set", {"id": driver, "value": [1, 0]})
    linked = client.call("stroke_read", {"node": node})
    assert linked["value"] == 1 and linked["sample"] == raised
    assert client.call("stroke_read", {"node": node, "value": 0})["sample"] == base
    assert frame(client, output, "linked")[1](0, 8)[3] == 255
    edit("parameter_unlink", id=driver, target=param)
    edit("parameter_set_repeat", id=param, repeat=True)
    for value, wrapped, y in [(1, -1, 0), (2.5, .5, 4)]:
        sample = client.call("stroke_read", {"node": node, "value": value})
        assert sample["value"] == wrapped and sample["sample"] == line(y, 8)
    edit("animation_create", name="Loop")
    edit("animation_key_set", name="Loop", parameter=param, axis=0, frame=0, value=1, interpolation="Linear")
    client.call("animation_seek", {"name": "Loop", "frame": 0})
    assert client.call("stroke_read", {"node": node})["sample"] == base
    loop, pixel = frame(client, output, "loop")
    assert pixel(0, 0)[3] == 255 and pixel(0, 8)[3] == 0
    assert frame(client, output, "wrapped", values={str(param): [1, 0]})[0] == loop
    client.call("animation_reset")

    # A constant exactly at the mask threshold must never leak isolated opaque pixels.
    mask = edit("stroke_create", name="Threshold", points=line(0, 8, opacity=.5))["node"]
    edit("node_enabled_set", id=mask, enabled=False)
    edit("node_mask_edit", id=node, action="add", source=mask, mode="Mask")
    path = output / "threshold.png"
    draw(client, path, bounds=BOUNDS, size=(240, 240), values={str(param): [0, 0]})
    assert not any(decode(path.read_bytes())[2][3::4])


def run(args, directory):
    with contextlib.closing(agent["Core"](args.core, args.njc)) as client:
        model, hashes, stroke, values = create(client, directory)
    with contextlib.closing(agent["Core"](args.core, args.njc)) as client:
        client.call("open", {"path": str(directory / "stroke.inx")})
        assert snapshot(client)["model"] == model
        for i, pose in enumerate([{}, values]):
            assert frame(client, directory, f"reopened-{i}", values=pose)[0] == hashes[i]
        assert client.call("stroke_read", {"node": stroke, "value": .5})["sample"][0]["position"] == [-12, 4]
        # Keep the disabled stencil source. Only ordinary Parts should be packed into the atlas.
        for count, operation in enumerate(("open", "import_inp")):
            if count:
                image = directory / "ordinary.png"
                agent["write_png"](image, 8, 8, (0, 128, 64, 255))
                client.call("merge_images", {"paths": [str(image)], "expectedRevision": snapshot(client)["revision"]})
                hashes = [frame(client, directory, f"mixed-{i}", values=pose)[0] for i, pose in enumerate([{}, values])]
                assert hashes[0] != hashes[1]
            path = str(directory / f"brush-{count}.inp")
            result = client.call("export_inp", dict(path=path, atlasResolution=64, padding=2))
            assert result["atlases"] == count and stroke in result["skippedParts"]
            (client.replace if count else client.call)(operation, {"path": path})
            assert client.call("stroke_read", {"node": stroke, "value": .5})["sample"][0]["position"] == [-12, 4]
            for i, pose in enumerate([{}, values]):
                assert frame(client, directory, f"inp-{count}-{i}", values=pose)[0] == hashes[i]
        verify_composed_strokes(client, directory)
    print("Passed stroke creation, tracing, brushes, linked and repeating keys, masks, history and INX/INP reopen")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, default=BIN / "soul2d-core")
    parser.add_argument("--njc", type=Path, default=BIN / "njc")
    parser.add_argument("--output", type=Path)
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        run(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-strokes-") as work:
            run(options, Path(work))
