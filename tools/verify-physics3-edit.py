#!/usr/bin/env python3
"""Prove PHY01 over an owned HTTP MCP host using the synthetic GUI physics fixture.

Uses the committed synthetic CMO3 shared with editor_test_support. An explicit
--fixture must use the same schema and literal values, not a vendor model.
This checks transport, current-state resources, history and file bytes; it does
not establish native GUI behavior or Cubism vendor acceptance.
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import traceback
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[1]
URI = "resource://soul2d/document/physics-source"
sys.dont_write_bytecode = True


def load(name, filename):
    spec = importlib.util.spec_from_file_location(name, ROOT / "tools" / filename)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


DRIVER = load("physics_bake_proof", "verify-animation-physics-bake.py")
EXPORT = load("physics_export_oracle", "verify-physics3-export.py")
CAFF = load("caff_proof", "verify-caff-authoring.py")
SOURCE = load("source_proof", "verify-cmo-source.py")


def rpc(host, label, *arguments):
    command = [str(host.njc), "--port", str(host.port), *arguments]
    response = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, timeout=30)
    (host.run / f"{label}.json").write_text(response.stdout)
    (host.run / f"{label}.stderr").write_text(response.stderr)
    with (host.run / "commands.jsonl").open("a") as log:
        log.write(json.dumps({"label": label, "command": command, "exit": response.returncode}) + "\n")
    response.check_returncode()
    envelope = json.loads(response.stdout)
    assert "error" not in envelope, envelope
    return envelope["result"]


def resource(host, label):
    result = rpc(host, label, "resources", "read", URI)
    return json.loads(result["contents"][0]["text"])


def view(host, label):
    result = host.call(label, "live2d_physics3_read", {})
    assert resource(host, f"{label}-resource") == result, label
    return result


def edit(host, label, **arguments):
    snapshot = host.call(f"{label}-before", "snapshot", {})
    return host.call(label, "live2d_physics3_edit",
                     {"expectedRevision": snapshot["revision"], **arguments})


def preserved_bytes(source, saved):
    old, new = source.read_bytes(), saved.read_bytes()
    assert old[:58] == new[:58] and old[-2:] == new[-2:], "CAFF envelope changed"
    original_entries, original_xml = CAFF.decode(old)
    saved_entries, saved_xml = CAFF.decode(new)
    assert len(original_entries) == len(saved_entries)
    for original, current in zip(original_entries, saved_entries):
        assert original[:4] == current[:4], "CAFF entry metadata changed"
        if original[0][0] != "main.xml":
            assert original == current, "opaque entry payload changed"
    expected_changes = [
        (b"<s xs.n='name'>Sway</s>", b"<s xs.n='name'>MCP &amp; Sway</s>"),
        (b"<f xs.n='delay'>0.6</f>", b"<f xs.n='delay'>0.800001</f>"),
    ]
    restored = saved_xml
    for original, edited in expected_changes:
        assert original_xml.count(original) == 1 and restored.count(edited) == 1
        restored = restored.replace(edited, original)
    assert restored == original_xml, "XML outside the two edited fields changed"
    assert b"keep-this-xml" in saved_xml and b"0.800001" in saved_xml


def verify(host, source):
    tools = {tool["name"]: tool for tool in host.tools()}
    assert tools["live2d_physics3_edit"]["inputSchema"]["required"] == ["expectedRevision"]
    assert tools["live2d_physics3_read"]["inputSchema"]["required"] == []
    host.call("open-fixture", "open", {"path": str(source)})
    resources = rpc(host, "resources-list", "resources", "list")["resources"]
    assert any(row["uri"] == URI for row in resources)
    initial = view(host, "initial")
    assert initial["fps"] == 60 and len(initial["groups"]) == 1, initial
    group = initial["groups"][0]
    assert group["name"] == "Sway" and group["inputs"][0]["source"] == "ParamTest", group
    assert len(group["vertices"]) == 2 and group["vertices"][1]["delay"] == 0.6, group
    assert group["vertices"][1]["radius"] == 3.0 and group["outputs"][0]["vertexIndex"] == 1

    original = host.call("before-y-input", "snapshot", {})
    edit(host, "set-y-input", group=0, list="inputs", index=0, field="type", value="Y")
    vertical_view = view(host, "y-input-view")
    assert vertical_view["groups"][0]["inputs"][0]["type"] == "Y"
    vertical = host.call("y-input-snapshot", "snapshot", {})
    expected = dict(original["model"])
    expected["physicsSource"] = expected["physicsSource"].replace("SRC_TO_X", "SRC_TO_Y", 1)
    assert vertical["model"] == expected and vertical["revision"] == original["revision"] + 1
    host.call("undo-y-input", "undo", {})
    assert host.call("undone-y-input", "snapshot", {})["model"] == original["model"]
    host.call("redo-y-input", "redo", {})
    assert view(host, "redone-y-input") == vertical_view
    host.call("restore-x-input", "undo", {})
    assert view(host, "restored-x-input") == initial

    edit(host, "rename", group=0, field="name", value="MCP & Sway")
    assert view(host, "renamed")["groups"][0]["name"] == "MCP & Sway"
    edit(host, "precision", group=0, list="vertices", index=1, field="delay", value=0.800001)
    precise = view(host, "precise")
    assert precise["groups"][0]["vertices"][1]["delay"] == 0.800001
    edit(host, "radius", group=0, list="vertices", index=1, field="radius", value=4.5)
    assert view(host, "radius-edited")["groups"][0]["vertices"][1]["radius"] == 4.5
    host.call("undo-radius", "undo", {})
    assert view(host, "radius-undone") == precise
    host.call("undo-precision", "undo", {})
    assert view(host, "precision-undone")["groups"][0]["vertices"][1]["delay"] == 0.6
    host.call("redo-precision", "redo", {})
    assert view(host, "precision-redone") == precise

    before = host.call("before-refusals", "snapshot", {})
    invalid = [
        {"expectedRevision": before["revision"] - 1, "group": 0, "field": "name", "value": "stale"},
        {"group": 0, "field": "name", "value": "invalid", "remove": "yes"},
        {"group": 0, "list": "inputs", "index": 0, "field": "weight", "value": 101},
        {"group": 0, "list": "vertices", "index": 1, "field": "delay", "value": -0.5},
        {"group": 0, "list": "inputs", "insert": 1,
         "value": {"source": "ParamTest", "type": "X", "bogus": True}},
        {"group": 0, "list": "vertices", "insert": 0,
         "value": {"x": 0, "y": 0, "mobility": 1, "delay": 0.5, "acceleration": 1, "radius": 0}},
    ]
    invalid.extend({"group": 0, "list": name, "index": 999, "remove": True}
                   for name in ["inputs", "outputs", "vertices"])
    for index, arguments in enumerate(invalid):
        host.call(f"refused-{index}", "live2d_physics3_edit",
                  {"expectedRevision": before["revision"], **arguments}, expected_error=True)
        assert host.call(f"after-refusal-{index}", "snapshot", {}) == before, arguments
    assert view(host, "after-refusals") == precise

    edit(host, "insert-input", group=0, list="inputs", insert=1,
         value={"source": "ParamTest", "type": "Angle", "weight": 25})
    inputs = view(host, "input-inserted")["groups"][0]["inputs"]
    assert len(inputs) == 2 and inputs[1]["type"] == "Angle" and inputs[1]["weight"] == 25
    edit(host, "remove-input", group=0, list="inputs", index=1, remove=True)
    assert view(host, "input-removed") == precise
    edit(host, "insert-vertex", group=0, list="vertices", insert=1,
         value={"x": 1.5, "y": 2.5, "mobility": 0.9, "delay": 0.7, "acceleration": 1.2, "radius": 1})
    inserted = view(host, "vertex-inserted")["groups"][0]
    assert len(inserted["vertices"]) == 3 and inserted["vertices"][1]["x"] == 1.5
    assert inserted["outputs"][0]["vertexIndex"] == 2
    host.call("undo-insertion", "undo", {})
    assert view(host, "insertion-undone") == precise
    host.call("redo-insertion", "redo", {})
    assert view(host, "insertion-redone")["groups"][0]["outputs"][0]["vertexIndex"] == 2
    edit(host, "remove-vertex", group=0, list="vertices", index=1, remove=True)
    assert view(host, "vertex-removed") == precise

    exported = host.run / "authored.physics3.json"
    document = host.call("export", "live2d_physics3_export", {"path": str(exported)})
    assert json.loads(exported.read_text()) == document
    assert document["PhysicsSettings"][0]["Vertices"][1]["Delay"] == 0.8
    exported_bytes = exported.read_bytes()
    host.call("refuse-export-overwrite", "live2d_physics3_export",
              {"path": str(exported)}, expected_error=True)
    assert exported.read_bytes() == exported_bytes
    saved = host.run / "authored.cmo3"
    host.call("save", "save", {"path": str(saved), "mark_saved": True})
    preserved_bytes(source, saved)
    host.call("reopen", "open", {"path": str(saved)})
    assert view(host, "reopened") == precise

    edit(host, "remove-last-group", group=0, remove=True)
    empty = host.call("empty-snapshot", "snapshot", {})
    assert view(host, "empty-view")["groups"] == []
    created_group = {"name": "First & only", "normalization": {
        "position": {"min": -10, "default": 0, "max": 10},
        "angle": {"min": -30, "default": 0, "max": 30}},
        "inputs": [{"source": "ParamTest", "type": "Y"}],
        "outputs": [{"destination": "ParamTest", "vertexIndex": 1}],
        "vertices": [{key: vertex[key] for key in ("x", "y", "mobility", "delay", "acceleration", "radius")}
                     for vertex in precise["groups"][0]["vertices"]]}
    edit(host, "create-first-group", insert=0, value=created_group)
    created = host.call("created-snapshot", "snapshot", {})
    assert created["revision"] == empty["revision"] + 1
    xml = ET.fromstring(created["model"]["physicsSource"])
    group_guid = xml.find("./carray_list/CPhysicsSettingsSource/CPhysicsSettingsGuid[@xs.n='guid']").get("uuid")
    assert group_guid
    assert xml.find("./CPhysicsSettingsGuid[@xs.n='selectedCubismPhysics']").get("uuid") == group_guid
    first = view(host, "first-group-view")
    assert first["groups"][0]["name"] == created_group["name"]
    assert first["groups"][0]["normalization"] == created_group["normalization"]
    assert first["groups"][0]["inputs"][0]["type"] == "Y"
    assert first["groups"][0]["inputs"][0]["typeToken"] == "SRC_TO_Y"
    assert first["groups"][0]["inputs"][0]["editable"] is True
    assert first["groups"][0]["vertices"][1]["delay"] == 0.800001
    host.call("undo-first-group", "undo", {})
    assert host.call("undone-first-snapshot", "snapshot", {})["model"] == empty["model"]
    host.call("redo-first-group", "redo", {})
    assert host.call("redone-first-snapshot", "snapshot", {})["model"] == created["model"]
    first_path = host.run / "first-group.cmo3"
    host.call("save-first-group", "save", {"path": str(first_path)})
    host.call("reopen-first-group", "open", {"path": str(first_path)})
    assert view(host, "first-group-reopened") == first
    vertical_path = host.run / "vertical.physics3.json"
    vertical = host.call("export-vertical", "live2d_physics3_export", {"path": str(vertical_path)})
    assert json.loads(vertical_path.read_text()) == vertical
    assert EXPORT.derive(CAFF.decode(first_path.read_bytes())[1]) == vertical
    assert vertical["PhysicsSettings"][0]["Input"][0]["Type"] == "Y"
    assert "Scale" not in vertical["PhysicsSettings"][0]["Input"][0]
    host.call("attach-vertical", "live2d_physics_attach", {"path": str(vertical_path)})
    host.call("stabilize-vertical", "live2d_physics_stabilize", {})
    host.call("step-vertical", "live2d_physics_step", {"dt": 1 / 60})
    assert host.call("after-vertical-simulation", "snapshot", {})["model"] == created["model"]
    edit(host, "duplicate-first-group", group=0, duplicate=True)
    duplicated = host.call("duplicated-first-snapshot", "snapshot", {})
    xml = ET.fromstring(duplicated["model"]["physicsSource"])
    guids = [node.get("uuid") for node in xml.findall("./carray_list/CPhysicsSettingsSource/CPhysicsSettingsGuid[@xs.n='guid']")]
    assert len(guids) == 2 and guids[0] == group_guid and guids[1] != group_guid
    assert xml.find("./CPhysicsSettingsGuid[@xs.n='selectedCubismPhysics']").get("uuid") == group_guid
    edit(host, "remove-selected-first-group", group=0, remove=True)
    remaining = host.call("remaining-first-snapshot", "snapshot", {})
    xml = ET.fromstring(remaining["model"]["physicsSource"])
    assert xml.find("./CPhysicsSettingsGuid[@xs.n='selectedCubismPhysics']").get("uuid") == guids[1]
    edit(host, "remove-final-first-group", group=0, remove=True)
    cleared = host.call("cleared-first-snapshot", "snapshot", {})
    assert ET.fromstring(cleared["model"]["physicsSource"]).find("./null[@xs.n='selectedCubismPhysics']") is not None
    verify_detach(host, source)
    verify_new_storage_and_axes(host, source, created_group)


def verify_new_storage_and_axes(host, source, group):
    original = source.read_bytes()
    entries, xml = CAFF.decode(original)

    def open_variant(label, text):
        updated = [(*entry[:-1], SOURCE.zip_main_xml(entry[-1], text))
                   if entry[0][0] == "main.xml" else entry for entry in entries]
        path = host.run / f"{label}.cmo3"
        path.write_bytes(SOURCE.encode_caff(original, updated))
        return host.call(f"open-{label}", "open", {"path": str(path)})

    start = xml.index(b"<CPhysicsSettingsSourceSet ")
    stop = xml.index(b"</CPhysicsSettingsSourceSet>") + len(b"</CPhysicsSettingsSourceSet>")
    before = open_variant("bare", xml[:start] + xml[stop:])
    assert view(host, "bare-view")["present"] is False
    edit(host, "initialize-bare", initialize=True, insert=0, value=group)
    after = view(host, "initialized")
    assert after["groups"][0]["name"] == group["name"]
    host.call("undo-initialization", "undo", {})
    assert host.call("undone-initialization", "snapshot", {})["model"] == before["model"]
    host.call("redo-initialization", "redo", {})
    assert view(host, "redone-initialization") == after
    saved = host.run / "initialized.cmo3"
    host.call("save-initialization", "save", {"path": str(saved)})
    host.call("reopen-initialization", "open", {"path": str(saved)})
    assert view(host, "reopened-initialization") == after
    start = xml.index(b"<CPhysicsOutput>")
    stop = xml.index(b"</CPhysicsOutput>")
    for axis in ("X", "Y"):
        output = xml[start:stop].replace(b"SRC_TO_G_ANGLE", f"SRC_TO_{axis}".encode())
        output += b"<GVector2 xs.n='translationScale'><f xs.n='x'>8.5000</f><f xs.n='y'>2</f></GVector2>"
        open_variant(f"output-{axis}", xml[:start] + output + xml[stop:])
        row = view(host, f"output-{axis}")["groups"][0]["outputs"][0]
        assert row["type"] == axis and row["translationScaleXEditable"] and row["translationScaleYEditable"]
        target = dict(group=0, list="outputs", index=0)
        for component, value, expected in [("Y", -7.125001, 8.5), ("X", 1.234567, 1.235)]:
            label = f"output-{axis}-scale-{component}"
            edit(host, f"edit-{label}", field=f"translationScale{component}", value=value, **target)
            row = view(host, label)["groups"][0]["outputs"][0]
            assert row[f"translationScale{component}"] == value
            exported = host.call(f"export-{label}", "live2d_physics3_export", {})
            out = exported["PhysicsSettings"][0]["Output"][0]
            assert out["Type"] == "Angle" and out["Scale"] == expected
        saved = host.run / f"changed-{axis}.cmo3"
        host.call(f"save-{axis}", "save", {"path": str(saved)})
        host.call(f"reopen-{axis}", "open", {"path": str(saved)})
        assert view(host, f"reopened-{axis}")["groups"][0]["outputs"][0] == row
    assert source.read_bytes() == original


def verify_detach(host, source):
    original = source.read_bytes()
    entries, xml = CAFF.decode(original)
    assert xml.count(b"<CPhysicsSettingsSourceSet ") == 1 and xml.count(b"</root>") == 1
    shared_xml = xml.replace(b"<CPhysicsSettingsSourceSet ",
                             b"<CPhysicsSettingsSourceSet xs.id='shared-physics-set' ", 1)
    guid = b"8c743936-cf77-421d-a3b4-81ca16b80880"
    assert shared_xml.count(b"<CPhysicsSettingsSource>") == 1
    shared_xml = shared_xml.replace(b"<CPhysicsSettingsSource>",
        b"<CPhysicsSettingsSource><CPhysicsSettingsGuid xs.n='guid' uuid='" + guid + b"'/>", 1)
    shared_xml = shared_xml.replace(b"</CPhysicsSettingsSourceSet>",
        b"<CPhysicsSettingsGuid xs.n='selectedCubismPhysics' uuid='" + guid + b"'/></CPhysicsSettingsSourceSet>", 1)
    for field in [b"source", b"destination"]:
        old = b"xs.n='" + field + b"' uuid='parameter-guid'"
        assert shared_xml.count(old) == 1
        shared_xml = shared_xml.replace(old, b"xs.n='" + field + b"' xs.ref='shared-parameter-guid'")
    shared_xml = shared_xml.replace(b"</root>",
        b"<CParameterGuid xs.id='shared-parameter-guid' uuid='parameter-guid'/></root>")
    shared_xml = shared_xml.replace(b"</root>", b"<CPhysicsSettingsSourceSet xs.ref='shared-physics-set'/></root>")
    updated = [(*entry[:-1], SOURCE.zip_main_xml(entry[-1], shared_xml))
               if entry[0][0] == "main.xml" else entry for entry in entries]
    shared_path = host.run / "shared.cmo3"
    shared_path.write_bytes(SOURCE.encode_caff(original, updated))
    shared_bytes = shared_path.read_bytes()
    host.replace("open-shared", "open", {"path": str(shared_path)})
    before = host.call("shared-before", "snapshot", {})
    before_view = view(host, "shared-view")
    assert before_view["editable"] is False
    host.call("refuse-implicit-detach", "live2d_physics3_edit", {
        "expectedRevision": before["revision"], "group": 0, "field": "name", "value": "implicit"}, expected_error=True)
    assert host.call("after-implicit-refusal", "snapshot", {}) == before
    host.call("refuse-shared-y-input", "live2d_physics3_edit", {
        "expectedRevision": before["revision"], "group": 0, "list": "inputs", "index": 0,
        "field": "type", "value": "Y"}, expected_error=True)
    assert host.call("after-shared-y-refusal", "snapshot", {}) == before
    edit(host, "detach", detach=True)
    detached = host.call("detached-snapshot", "snapshot", {})
    detached_view = view(host, "detached-view")
    assert detached["revision"] == before["revision"] + 1
    assert detached["model"]["parameters"] == before["model"]["parameters"]
    assert detached_view["editable"] is True
    detached_xml = ET.fromstring(detached["model"]["physicsSource"])
    selected = next(node for node in detached_xml if node.get("xs.n") == "selectedCubismPhysics")
    group = next(detached_xml.iter("CPhysicsSettingsSource"))
    group_guid = next(node.get("uuid") for node in group if node.get("xs.n") == "guid")
    assert group_guid != guid.decode() and selected.get("uuid") == group_guid
    assert all(node.get("xs.ref") == "shared-parameter-guid" and node.get("uuid") is None
               for node in detached_xml.iter("CParameterGuid"))
    assert detached_view["groups"][0]["vertices"][1]["delay"] == 0.6
    edit(host, "detach-again", detach=True)
    assert host.call("detached-again-snapshot", "snapshot", {}) == detached
    edit(host, "edit-detached", group=0, list="vertices", index=1, field="delay", value=0.75)
    edited = host.call("detached-edited-snapshot", "snapshot", {})
    assert view(host, "detached-edited-view")["groups"][0]["vertices"][1]["delay"] == 0.75
    host.call("undo-detached-edit", "undo", {})
    assert host.call("detached-edit-undone", "snapshot", {})["model"] == detached["model"]
    host.call("undo-detach", "undo", {})
    assert host.call("detach-undone", "snapshot", {})["model"] == before["model"]
    host.call("redo-detach", "redo", {})
    host.call("redo-detached-edit", "redo", {})
    assert host.call("detached-edit-redone", "snapshot", {})["model"] == edited["model"]
    saved = host.run / "shared-detached.cmo3"
    host.call("save-detached", "save", {"path": str(saved)})
    saved_entries, saved_xml = CAFF.decode(saved.read_bytes())
    for old, new in zip(entries, saved_entries):
        assert old[:4] == new[:4]
        if old[0][0] != "main.xml":
            assert old == new, "detachment changed an opaque CAFF entry"
    start = shared_xml.index(b"<CPhysicsSettingsSourceSet xs.id='shared-physics-set'")
    end = shared_xml.index(b"</CPhysicsSettingsSourceSet>", start) + len(b"</CPhysicsSettingsSourceSet>")
    assert shared_xml[start:end] in saved_xml, "detachment lost the original shared definition"
    host.call("reopen-detached", "open", {"path": str(saved)})
    assert host.call("detached-reopened-snapshot", "snapshot", {})["model"] == edited["model"]
    assert view(host, "detached-reopened-view")["groups"][0]["vertices"][1]["delay"] == 0.75
    assert shared_path.read_bytes() == shared_bytes and source.read_bytes() == original


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--core", required=True, type=Path)
    parser.add_argument("--njc", required=True, type=Path)
    parser.add_argument("--fixture", type=Path, default=ROOT / "rust/tests/fixtures/physics3-editor.cmo3",
                        help="synthetic GUI physics fixture (defaults to the committed test asset)")
    args = parser.parse_args()
    evidence = ROOT / "build/verification/ani236"
    evidence.mkdir(parents=True, exist_ok=True)
    run = Path(tempfile.mkdtemp(prefix="mcp-", dir=evidence))
    result = {"passed": False, "scope": "Synthetic PHY01 HTTP MCP; no native GUI or vendor acceptance",
              "run": str(run)}
    host = None
    try:
        paths = [args.core.resolve(), args.njc.resolve(), args.fixture.resolve(), Path(__file__).resolve()]
        paths.extend(ROOT / name for name in [
            "rust/src/authoring_physics.rs", "rust/src/authoring.rs", "rust/src/native_physics.rs",
            "rust/src/authoring_scene.rs",
            "rust/src/authoring_edit.rs", "rust/src/lib.rs", "rust/src/mcp.rs", "rust/Cargo.lock",
            "tools/verify-cmo-source.py", "tools/verify-caff-authoring.py", "tools/verify-rust-core.py",
            "tools/verify-physics3-export.py",
        ])
        result["inputHashes"] = {str(path): hashlib.sha256(path.read_bytes()).hexdigest() for path in paths}
        source = run / "source.cmo3"
        source.write_bytes(args.fixture.read_bytes())
        host = DRIVER.Host(run, args.core.resolve(), args.njc.resolve(), DRIVER.free_port())
        result["hostPid"] = host.child.pid
        host.wait_ready()
        verify(host, source)
        result["passed"] = True
    except Exception:
        result["error"] = traceback.format_exc()
    finally:
        if host is not None:
            try:
                host.close()
            except Exception:
                result["cleanupError"] = traceback.format_exc()
                result["passed"] = False
            result["hostExited"] = host.child.poll() is not None
            result["passed"] = result["passed"] and result["hostExited"]
        (run / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({"passed": result["passed"], "run": str(run)}))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
