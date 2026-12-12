#!/usr/bin/env python3
"""Start from a blank Soul2D project, then create, pose, mask and weld independent PNG layers over MCP."""

import argparse
import contextlib
import runpy
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
workflow = runpy.run_path(str(ROOT / "tools/verify-model-workflow.py"))
agent = workflow["agent"]
draw, snapshot, tree = (workflow[name] for name in ("draw", "snapshot", "tree"))
BIN = workflow["BIN"]


def create(client, directory):
    client.call("new")
    initial = snapshot(client)
    assert not initial["model"]["nodes"].get("children") and not initial["model"]["param"]

    def refused(tool, args, reason=""):
        before = snapshot(client)
        try:
            client.call(tool, args)
        except RuntimeError as exc:
            assert reason in str(exc), (tool, str(exc))
        else:
            raise AssertionError(f"{tool} accepted {args}")
        assert snapshot(client) == before, tool

    def edit(tool, *, changed=True, **args):
        before = snapshot(client)
        revision = before["revision"]
        refused(tool, dict(args, expectedRevision=revision - 1), "revision conflict")
        result = client.call(tool, dict(args, expectedRevision=revision))
        after = snapshot(client)
        if changed:
            assert after["revision"] == revision + 1 and after["model"] != before["model"], (tool, args)
        else:
            assert after == before, (tool, args)
        return result

    def node(uid):
        return next(n for n in tree(snapshot(client)["model"]["nodes"]) if n["uuid"] == uid)

    def frame(name, **options):
        return draw(client, directory / (name + ".png"), bounds=(-16, -16, 16, 16), size=(128, 128), **options)

    def center(name):
        frame(name)
        w, h, rgba = workflow["decode_png"]((directory / (name + ".png")).read_bytes())
        i = (h // 2 * w + w // 2) * 4
        return tuple(rgba[i:i + 4])

    refused("node_create", {"className": "Node", "expectedRevision": True}, "expectedRevision")
    group = edit("node_create", className="Node", name="Artwork")["created"][0]["uuid"]
    pngs = [directory / (name + ".png") for name in ("blue", "red", "mask")]
    for path, color, width in zip(pngs, [(0, 0, 255, 255), (255, 0, 0, 255), (255, 255, 255, 255)], [24, 16, 8]):
        agent["write_png"](path, width, 16, color)
    edit("merge_images", paths=[str(p) for p in pngs], parent=group)
    parts = workflow["part_ids"](snapshot(client)["model"])
    blue, red, mask = (parts[p.name] for p in pngs)
    imported = snapshot(client)["model"]
    edit("mesh_edit", id=red, edits=[{"op": "move", "indices": [0], "delta": [1, 0]}])
    edit("automesh_generate", id=blue, algorithm="grid", x_segments=3, y_segments=3)
    edit("node_cut", nodes=[mask])
    edit("node_paste", parent=group)
    for _ in range(4):
        client.call("undo")
    assert snapshot(client)["model"] == imported
    edit("node_rename", id=red, name="Ribbon")
    edit("node_rename", id=red, name="Ribbon", changed=False)
    edit("node_enabled_set", id=mask, enabled=False)
    edit("node_transform", id=blue, zsort=30)
    edit("node_transform", id=red, zsort=-20)
    assert center("plain") == (255, 0, 0, 255)
    edit("node_property_set", id=red, property="tint", value=[0.5, 1, 1])
    assert center("multiply") == (128, 0, 0, 255)
    edit("node_property_set", id=red, property="screenTint", value=[0, 0.25, 0])
    assert center("screen") == (128, 64, 0, 255)
    edit("node_property_set", id=red, property="opacity", value=0.5)
    pixel = center("opacity")
    assert pixel[:2] == (64, 32) and pixel[2] in (127, 128) and pixel[3] == 255, pixel
    edit("node_property_set", id=red, property="blend_mode", value="Multiply")
    edit("node_property_set", id=red, property="alphaBlend", value="Atop")
    assert center("overlap")[:2] == (0, 0)
    refused("node_property_set", {"id": red, "property": "blend_mode", "value": "Difference"})
    edit("node_property_set", id=red, property="blend_mode", value="Normal")
    edit("node_property_set", id=red, property="alphaBlend", value="Over")
    edit("node_mask_edit", id=red, action="add", source=mask, mode="Mask")
    assert center("inside") == pixel
    edit("node_mask_edit", id=red, action="mode", source=mask, mode="DodgeMask")
    assert center("outside") == (0, 0, 255, 255)
    edit("node_mask_edit", id=red, action="mode", source=mask, mode="Mask")
    edit("node_convert", nodes=[group], className="Composite")
    assert node(group)["type"] == "Composite" and center("offscreen") == pixel
    edit("node_property_set", id=group, property="opacity", value=0.75)
    assert center("faded")[3] == 191
    print("Passed mask, inverted mask, offscreen and color composition pixel checks", flush=True)

    warp = edit("node_create", className="GridDeformer", parents=[group], name="Bend")["created"][0]["uuid"]
    edit("deformer_define_grid", nodes=[warp], axisX=[-20, 0, 20], axisY=[-20, 0, 20])
    edit("node_move", nodes=[red], parent=warp)
    edit("deformer_create_rotation", parent=group, children=[warp], name="Turn", pivot=[0, 0], handleLength=12)
    pivot = next(n["uuid"] for n in tree(node(group)) if n["name"] == "Turn")
    assert node(pivot)["children"][0]["uuid"] == warp and node(warp)["children"][0]["uuid"] == red
    refused("node_move", {"nodes": [pivot], "parent": red})
    param = edit("parameter_create", name="Spin", dimensions=1)["uuid"]
    edit("parameter_rename", id=param, name="Angle")
    edit("binding_set_trs", nodes=[pivot], parameter=param, key=[2, 0], rotation_degrees=36)
    edit("binding_set_trs", nodes=[pivot], parameter=param, key=[0, 0], rotation_degrees=-36)
    values = {str(param): [1, 0]}
    before = client.call("scene_geometry", {"values": values})["parts"]
    edit("part_set_weld", part=red, target=blue, indices=[0, -1, -1, -1], weight=0.5)
    welded = client.call("scene_geometry", {"values": values})["parts"]
    assert before != welded and node(red)["weldedLinks"] and node(blue)["weldedLinks"]
    edit("part_clear_weld", part=red, target=blue)
    assert client.call("scene_geometry", {"values": values})["parts"] == before
    client.call("undo")
    assert client.call("scene_geometry", {"values": values})["parts"] == welded
    rig = snapshot(client)["model"]
    edit("node_delete", nodes=[pivot])
    assert all(n["uuid"] != red for n in tree(snapshot(client)["model"]["nodes"]))
    assert client.call("undo")["model"] == rig
    client.call("redo")
    assert client.call("undo")["model"] == rig
    edit("parameter_delete", id=param)
    assert not snapshot(client)["model"]["param"]
    assert client.call("undo")["model"] == rig
    frames = [frame("rest"), frame("turned", values=values)]
    assert frames[0] != frames[1]
    client.call("save", {"path": str(directory / "objects.inx"), "mark_saved": True})
    for path in pngs:
        path.rename(path.with_suffix(".detached"))
    print("Passed keyed rotation, warp parenting, reciprocal welds, deletion and undo", flush=True)
    return rig, values, frames


def run(args, directory):
    with contextlib.closing(agent["Core"](args.core, args.njc)) as client:
        model, values, frames = create(client, directory)
    with contextlib.closing(agent["Core"](args.core, args.njc)) as client:
        client.call("open", {"path": str(directory / "objects.inx")})
        assert snapshot(client)["model"] == model
        for index, pose in enumerate([{}, values]):
            digest = draw(client, directory / f"reopened-{index}.png", bounds=(-16, -16, 16, 16),
                          size=(128, 128), values=pose)
            assert digest == frames[index]
    print("Passed standalone model and render readback in an independent process")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", type=Path, default=BIN / "soul2d-core")
    parser.add_argument("--njc", type=Path, default=BIN / "njc")
    parser.add_argument("--output", type=Path)
    options = parser.parse_args()
    if options.output:
        options.output.mkdir(parents=True)
        run(options, options.output.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="soul2d-objects-") as temporary:
            run(options, Path(temporary))
