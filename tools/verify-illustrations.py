#!/usr/bin/env python3
"""Make and evaluate local CC0 split references. Only source.png goes to the proposing client."""

import argparse
import base64
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / "out/rust/debug"
quality = runpy.run_path(str(ROOT / "tools/verify-part-split-quality.py"))
decode = quality["REAL"].decode_png
digest = quality["digest"]
ARCHIVE = "ff08976d4b93c10cca1e2d67a99588fa82e63737676be543d6f5929606c13b93"
URL = "https://opengameart.org/content/modular-character-pack"
THRESHOLD = 0.90
SPRITES = (
    "tint1_leg", "pantsBrown_short", "blackShoe1", "tint1_hand", "tint1_arm", "blueArm_short", "pantsBrown1",
    "tint1_neck", "tint4_neck", "blueShirt1", "pineShirt1", "tint1_head", "tint4_head", "eyeBlue_large",
    "eyeBlack_large", "mouth_happy", "mouth_glad", "blackMan5", "brown1Man2",
)


def write(path, result):
    path.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def prepare(archive, example, out):
    assert digest(archive) == ARCHIVE, "expected Kenney's pinned CC0 character pack"
    out.mkdir(parents=True, exist_ok=False)
    sprites = out / "sprites"
    sprites.mkdir()
    with zipfile.ZipFile(archive) as assets:
        for name in SPRITES:
            matches = [item for item in assets.infolist() if item.filename.startswith("PNG/")
                       and Path(item.filename).name == name + ".png"]
            assert len(matches) == 1 and matches[0].file_size < 100_000
            (sprites / (name + ".png")).write_bytes(assets.read(matches[0]))
    subprocess.run([example, sprites, out / "reference"], check=True)
    receipt = {"creator": "Kenney", "license": "CC0", "url": URL, "archiveSha256": ARCHIVE,
               "perPartThreshold": THRESHOLD, "references": {}}
    for layout in ["bust", "full"]:
        ref = out / "reference" / layout
        receipt["references"][layout] = {item.name: digest(item) for item in ref.iterdir()}
    write(out / "protocol.json", receipt)


def score(ref, masks, require_pass=False):
    """Count all pixels in the union for each exact name, including false positives on transparency."""
    names = json.loads((ref / "names.json").read_text(encoding="utf-8"))
    w, h, channels, truth = decode((ref / "owners.png").read_bytes())
    assert channels == 1 and len(set(names)) == len(names)
    assert set(truth) == set(range(len(names) + 1))  # 0 is the transparent background.
    predicted = {}
    hits = bytearray(w*h)
    for name, images in masks.items():
        # Several meshes may have the same inferred identity. Count their union once.
        selected = bytearray(w*h)
        for png in images if isinstance(images, list) else [images]:
            pw, ph, channels, weights = decode(png)
            assert (w, h, 1) == (pw, ph, channels)
            for i, value in enumerate(weights):
                if value >= 128:
                    selected[i] = 1
        predicted[name] = selected
        for i, value in enumerate(selected):
            hits[i] += value
    rows = {}
    for owner, name in enumerate(names, 1):
        selected = predicted.get(name, bytes(w*h))
        intersection = sum(label == owner and bit for label, bit in zip(truth, selected))
        union = truth.count(owner) + sum(selected) - intersection
        rows[name] = {"intersection": intersection, "union": union, "iou": intersection / union}
    result = {"parts": rows, "extra": sorted(set(predicted) - set(names)),
              "wrongCoverage": sum(n != int(bool(label)) for n, label in zip(hits, truth)),
              "minimumIoU": min(row["iou"] for row in rows.values())}
    result["passed"] = (not result["extra"] and result["wrongCoverage"] == 0 and result["minimumIoU"] >= THRESHOLD)
    if require_pass:
        assert result["passed"], result
    return result


def reconstruction(ref, rendered):
    w, h, channels, source = decode((ref / "source.png").read_bytes())
    rw, rh, rc, composed = decode(rendered)
    assert (w, h, channels) == (rw, rh, rc) == (w, h, 4)
    if source != composed:
        count = sum(source[i:i+4] != composed[i:i+4] for i in range(0, len(source), 4))
        raise AssertionError(f"{count} RGBA pixels changed in {ref.name}")
    return {"pixels": w*h, "rgbaDifferences": 0,
            "renderSha256": hashlib.sha256(rendered).hexdigest()}


def image(client, command, args=None):
    if command == "read":
        item = client.read(args)
        data = item["blob"]
    else:
        result = client.rpc("tools", "call", command, "--json", json.dumps(args or {}))
        assert not result.get("isError"), command
        data = next(i["data"] for i in result["content"] if i.get("type") == "image")
    return base64.b64decode(data, validate=True)


def refuse(client, tool, args):
    try:
        client.call(tool, args)
    except RuntimeError:
        return
    raise AssertionError(f"{tool} should have refused the request")


def evaluate(client, ref, proposal, dest, *, reviewed):
    report = client.call("split_propose", proposal)
    assert report["unclaimedPixels"] == report["multiplyClaimedPixels"] == 0
    assert report["reviewRequired"] and report["provider"] == "local-v1"
    overlay = image(client, "split_overlay")
    dest.with_suffix(".png").write_bytes(overlay)
    masks = {p["name"]: image(client, "read", "resource://soul2d/part-split/masks/" + p["name"])
             for p in report["parts"]}
    result = score(ref, masks, require_pass=reviewed)
    result["overlaySha256"] = hashlib.sha256(overlay).hexdigest()
    write(dest.with_suffix(".json"), result)
    return report, result


def skeleton(client, parts, render):
    """INX fitting is separate from split application. Check every source and a moving parameter."""
    root = client.call("node_create", {"className":"DepthRigRoot", "name":"Skeleton"})["created"][0]["uuid"]
    client.call("rig_add_skeleton", {"root":root})
    bones = {b["boneId"]:b["uuid"] for b in client.call("rig_list_bones", {"root":root})["items"]}
    assert len(bones) == 19
    client.call("rig_set_constraint", {"bone":bones["Head"], "constraint":{"allowParentToTargets":True}})
    mapping = {p["id"]:bones.get(p["name"], bones["Head"]) for p in parts}
    for target, bone in mapping.items():
        client.call("rig_add_source", {"root":root, "target":target, "bone":bone})
    client.call("rig_fit_human", {"root":root})
    params = client.call("rig_add_standard_parameters", {"root":root})
    assert [p["name"] for p in params] == ["Face::Yaw-Pitch", "Face::Roll", "Body::Yaw-Pitch", "Body::Roll"]
    snapshot = client.call("snapshot")
    rig = next(n for n in snapshot["model"]["nodes"]["children"] if n["uuid"] == root)
    assert {b["target"]:b["sourceBoneUuids"] for b in rig["bindings"]} == {k:[v] for k,v in mapping.items()}
    assert all(len(b["vertexWeights"][0]) > 4 and set(b["vertexWeights"][0]) == {1} for b in rig["bindings"])
    roll = params[1]["uuid"]
    rest = image(client, "render", render)
    client.call("value_set", {"id":roll, "value":[1,0]})
    moved = image(client, "render", render)
    assert moved != rest
    client.call("value_set", {"id":roll, "value":[0,0]})
    assert image(client, "render", render) == rest
    return roll, rest, moved


def check_seams(reference, posed):
    """Follow the horizontal displacement of each scanline, excluding silhouette edges."""
    w, h, channels, rgba = decode(reference)
    width, height, count, moved = decode(posed)
    assert (width, height, count) == (w, h, 4) and channels == 4
    checked = 0
    for y in range(h):
        start = y*w*4 + 3
        source = rgba[start:start+w*4:4]
        target = moved[start:start+w*4:4]
        left = [x for x, a in enumerate(source) if a >= 128]
        if not left:
            continue
        right = [x for x, a in enumerate(target) if a >= 128]
        assert right, f"row {y} disappeared"
        shift = round((right[0] + right[-1] - left[0] - left[-1]) / 2)
        for x in range(2, w-2):
            if min(source[x-2:x+3]) >= 200 and 0 <= x+shift < w:
                assert target[x+shift] >= 100, f"hole near {x},{y} after shift {shift}"
                checked += 1
    assert checked > 0


def recognition(client, ref, dest, parts, render, rest):
    """Blind the name hints and score the proposed and reviewed identity of each source mask."""
    owners = {p["id"]:p["name"] for p in parts}
    masks = {i:image(client, "read", "resource://soul2d/part-split/masks/" + name)
             for i, name in owners.items()}

    def labeled(items, reviewed):
        groups = {}
        for row in items:
            if row["name"] is not None:
                groups.setdefault(row["name"], []).append(masks[row["node"]])
        return score(ref, groups, require_pass=reviewed)

    revision = client.call("snapshot")["revision"]
    for index, node in enumerate(owners, 943):
        client.call("node_rename", {"id":node, "name":f"Layer {index}", "expectedRevision":revision})
        revision += 1
    before = client.call("snapshot")
    assert before["revision"] == revision
    req = {"provider":"local-v1", "layout":ref.name, "useNames":False}
    refuse(client, "deformer_recognize", dict(req, provider="remote"))
    refuse(client, "deformer_recognize", dict(req, nodes=[parts[0]["id"]]*2))
    guess = client.call("deformer_recognize", req)
    write(dest / "geometry.json", guess)
    assert guess["reviewRequired"] and guess["revision"] == revision
    assert {item["node"] for item in guess["items"]} == set(owners)
    assert all(item["original"].startswith("Layer ") and item["basis"] != "name" for item in guess["items"])
    assert client.call("snapshot") == before
    stats = {"before":labeled(guess["items"], False),
             "correct":sum(item["name"] == owners[item["node"]] for item in guess["items"])}
    # Replay the reviewed labels in this test only, outside the inference process.
    assignments = [{"node":node, "name":name} for node, name in owners.items()]
    review = {"provider":"local-v1", "reviewed":True, "expectedRevision":revision,
              "assignments":assignments, "rename":True, "controls":True}
    tool = "deformer_accept_recognition"
    for wrong in [dict(reviewed=False), dict(expectedRevision=revision-1), dict(assignments=[]),
                  dict(assignments=assignments[:1]*2), dict(assignments=[dict(assignments[0], name="invalid")])]:
        refuse(client, tool, dict(review, **wrong))
    assert client.call("snapshot") == before
    accepted = client.call(tool, review)
    after = client.call("snapshot")
    assert after["revision"] == revision+1 == accepted["revision"]
    assert after["history"]["position"] == before["history"]["position"] + 1
    roles = client.read("resource://soul2d/illustration/roles")
    assert roles == client.call("deformer_recognition_read")
    assert {p["node"]:p["name"] for p in roles["parts"]} == owners
    stats["after"] = labeled(roles["parts"], True)
    assert stats["correct"] == len(owners), "geometry-only recognition regressed"
    assert image(client, "render", render) == rest
    controls = accepted["controls"]
    assert [c["name"] for c in controls] == ["Face::Turn X", "Hair::Sway"]
    poses = {}
    for c, target in zip(controls, ["faceTurn", "sway"]):
        assert c["nodes"] and roles["targets"][target] == c["nodes"]
        pose = image(client, "render", dict(render, values={str(c["parameter"]):[1,0]}))
        assert pose != rest and pose not in poses.values()
        poses[c["parameter"]] = pose
    for turn in (-1, 0, 1):
        for sway in (-1, 0, 1):
            values = {str(c["parameter"]): [v, 0] for c, v in zip(controls, [turn, sway])}
            check_seams(rest, image(client, "render", dict(render, values=values)))
    assert client.call("undo")["model"] == before["model"]
    assert client.call("deformer_recognition_read")["parts"] == []
    assert client.call("redo")["model"] == after["model"]
    client.call("save", {"path":str((dest / "identified.inx").resolve())})
    stats["poses"] = {c["name"]:hashlib.sha256(poses[c["parameter"]]).hexdigest() for c in controls}
    return stats, poses, roles


def bust_recognition_checks(client, dest, parts, render):
    """Fitting must preserve inherited visibility and the draw order of overlapping Parts."""
    source = {"path":str((dest / "split.inx").resolve())}
    ids = {p["name"]:p["id"] for p in parts}
    head, eye = ids["Head"], ids["Eye.L"]
    tool = "deformer_accept_recognition"

    def review(before, *names, divisions=4):
        return {"provider":"local-v1", "expectedRevision":before["revision"], "reviewed":True,
                "controls":True, "divisions":divisions, "assignments":[{"node":ids[n], "name":n} for n in names]}

    def contains_eye(node):
        return node["uuid"] == eye or any(contains_eye(c) for c in node.get("children", []))

    def hidden_eye(load):
        load("open", source)
        client.call("node_move", {"nodes":[eye], "parent":head})
        client.call("node_enabled_set", {"id":head, "enabled":False})
        return client.call("snapshot")

    before = hidden_eye(client.call)
    rest = image(client, "render", render)
    accepted = client.call(tool, review(before, "Eye.L"))
    assert [p["node"] for p in accepted["parts"]] == [eye]
    assert contains_eye(client.call("node_get", {"id":head}))
    assert image(client, "render", render) == rest

    before = hidden_eye(client.replace)
    refuse(client, tool, review(before, "Head", "Eye.L"))
    assert client.call("snapshot") == before

    client.replace("open", source)
    client.call("node_transform", {"id":eye, "translation":[0,-24,0]})
    rest = image(client, "render", render)
    accepted = client.call(tool, review(client.call("snapshot"), "Head"))
    assert [p["node"] for p in accepted["parts"]] == [head]
    assert image(client, "render", render) == rest, "tied zsort changed the visible eye"

    client.replace("open", source)
    before = client.call("snapshot")
    refuse(client, tool, review(before, "Head", divisions=1))
    assert client.call("snapshot") == before


def check(args, layout):
    from contextlib import closing
    core = runpy.run_path(str(ROOT / "tools/verify-acp-agent.py"))["Core"]
    ref = args.out / "reference" / layout
    selected = json.loads((ROOT / "tools/fixtures/illustrations/reviewed.json").read_text(encoding="utf-8"))
    assert selected["sha256"] == ARCHIVE
    dest = args.out / layout
    dest.mkdir()
    result = {"input":digest(ref / "source.png"), "mode":"scripted replay of reviewed markers",
              "provider":"local-v1", "scope":"test session", "network":False, "billable":False}
    with closing(core(args.core, args.njc, local_illustration=True)) as client:
        blank = client.call("new")
        opening = client.call("split_open", {"path":str((ref / "source.png").resolve())})
        w, h = opening["width"], opening["height"]
        render = {"width":w, "height":h, "bounds":[-(w//2), -(h//2), w-w//2, h-h//2]}
        assert image(client, "read", "resource://soul2d/part-split/source") == (ref / "source.png").read_bytes()
        providers = client.call("illustration_providers")["providers"]
        assert len(providers) == 1 and providers[0]["enabled"] and not providers[0]["network"]
        command = {"provider":"local-v1", "draftRevision":opening["revision"],
                   "expectedRevision":blank["revision"], "padding":2}
        refuse(client, "split_propose", dict(command, provider="remote", layout=layout))
        refuse(client, "split_propose", dict(command, layout=layout, consent=True))
        refuse(client, "split_propose", dict(command, layout=layout, expectedRevision=blank["revision"]-1))
        auto, result["before"] = evaluate(client, ref, dict(command, layout=layout), dest / "auto", reviewed=False)
        refuse(client, "split_propose", dict(command, layout=layout))
        updated = dict(command, draftRevision=auto["revision"], markers=selected[layout])
        reviewed, result["after"] = evaluate(client, ref, updated, dest / "reviewed", reviewed=True)
        plan = client.read("resource://soul2d/part-split/plan")
        assert not plan["applied"] and plan["draftRevision"] == reviewed["revision"]
        write(dest / "plan.json", plan["plan"])
        # Exercise the editor's Mesh each new part checkbox. The explicit grid replay below must match it.
        apply = {"expectedRevision":plan["documentRevision"], "draftRevision":plan["draftRevision"], "automesh":True}
        refuse(client, "split_apply", apply)
        refuse(client, "split_apply", dict(apply, reviewed=True, draftRevision=auto["revision"]))
        refuse(client, "split_apply", dict(apply, reviewed=True, expectedRevision=0))
        assert client.call("snapshot")["model"] == blank["model"]
        # Simulated human side of this controlled fixture. The editor's ACP endpoint always refuses apply.
        committed = client.call("split_apply", dict(apply, reviewed=True))
        assert committed["automesh"] == {"meshed":len(selected[layout]), "skipped":[]}
        split = client.call("snapshot")
        assert split["partSplit"]["applied"] and split["history"]["count"] == split["history"]["position"] == 1
        assert split["revision"] == blank["revision"] + 1
        stacked = image(client, "render", render)
        result["reconstruction"] = reconstruction(ref, stacked)
        assert client.call("undo")["model"] == blank["model"]
        assert client.call("redo")["model"] == split["model"]
        assert image(client, "render", render) == stacked
        client.call("save", {"path":str((dest / "split.inx").resolve())})
        result["recognition"], poses, roles = recognition(client, ref, dest, committed["created"], render, stacked)
        if layout == "bust":
            bust_recognition_checks(client, dest, committed["created"], render)
        client.call("open", {"path":str((dest / "split.inx").resolve())})
        roll, rest, moved = skeleton(client, committed["created"], render)
        assert rest == stacked, f"{layout} neutral rig changed pixels"
        client.call("save", {"path":str((dest / "rigged.inx").resolve())})
    with closing(core(args.core, args.njc)) as client:
        assert not client.call("illustration_providers")["providers"][0]["enabled"]
        client.call("new")
        client.call("split_open", {"path":plan["plan"]["source"]["path"]})
        refuse(client, "split_propose", dict(command, layout=layout))
        client.call("split_close")
        replay = json.loads((dest / "plan.json").read_text(encoding="utf-8"))
        client.call("split_apply", {"plan":replay, "expectedRevision":1, "reviewed":True,
                                    "automesh":{"algorithm":"grid"}})
        assert client.call("snapshot")["model"] == split["model"]
        assert image(client, "render", render) == stacked
        client.replace("open", {"path":str((dest / "rigged.inx").resolve())})
        assert image(client, "render", render) == rest, f"{layout} rest changed after reopening"
        pose = dict(render, values={str(roll):[1,0]})
        assert image(client, "render", pose) == moved, f"{layout} Head rotation changed after reopening"
        client.call("open", {"path":str((dest / "identified.inx").resolve())})
        refuse(client, "deformer_recognize", {"provider":"local-v1", "layout":layout})
        loaded = client.read("resource://soul2d/illustration/roles")
        assert all(loaded[k] == roles[k] for k in ("parts", "grids", "targets"))
        assert image(client, "render", render) == stacked
        for key, expected in poses.items():
            assert image(client, "render", dict(render, values={str(key):[1,0]})) == expected
    result["meshCount"] = len(committed["created"])
    result["replayed"] = True
    result["reopenedPoseSha256"] = hashlib.sha256(moved).hexdigest()
    write(dest / "result.json", result)
    print(f"{layout}: {len(selected[layout])} Parts, minimum reviewed IoU {result['after']['minimumIoU']:.6f}, "
          "exact RGBA reconstruction, history, replay and rigged reopen passed", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path, help="local CC0 Kenney_characterPack_1.zip")
    parser.add_argument("--example", type=Path, default=BIN / "examples/split-reference")
    parser.add_argument("--core", type=Path, default=BIN / "soul2d-core")
    parser.add_argument("--njc", type=Path, default=BIN / "njc")
    parser.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    prepare(args.archive, args.example, args.out)
    print("Prepared independent reference labels for a bust and full body")
    if not args.prepare_only:
        for layout in ["bust", "full"]:
            check(args, layout)


if __name__ == "__main__":
    main()
