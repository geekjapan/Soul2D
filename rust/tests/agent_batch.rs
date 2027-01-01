//! `edit_batch`, `values_set`, `parameters_list`, `animations_list` and the tools that find other tools.

mod common;

use serde_json::{json, Value};
use soul2d_core::caller::{Caller, ToolProfile};
use soul2d_core::{mcp_discovery, Session};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const CMO3: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/physics3-editor.cmo3");

fn run(session: &mut Session, request: Value) -> Value {
    let response = session.handle_request(&request);
    assert_eq!(response["succeeded"], true, "{request} failed: {}", response["message"]);
    response["result"].clone()
}

/// A tool call as an MCP client makes it: the result, or the message of the refusal.
fn call(session: &mut Session, name: &str, arguments: Value) -> Result<Value, String> {
    let reply = session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments}})).unwrap();
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{reply}"));
    let structured = &reply["result"]["structuredContent"];
    // The text of a long result only points to the structured one.
    match (reply["result"]["isError"] == true, structured.is_object()) {
        (true, _) => Err(text.to_owned()),
        (false, true) => Ok(structured.clone()),
        (false, false) => Ok(serde_json::from_str(text).unwrap()),
    }
}

fn batch(session: &mut Session, edits: Value) -> Result<Value, String> {
    call(session, "edit_batch", json!({"edits": edits}))
}

fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir()
        .join(format!("soul2d-batch-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&path).unwrap();
    common::scratch(path)
}

fn part(id: u64, x: f64) -> Value {
    json!({"uuid": id, "name": format!("Quad {id}"), "type": "Part", "enabled": true, "zsort": 0.0,
        "transform": {"trans": [x, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
        "children": [], "lockToRoot": false, "pinToMesh": false,
        "mesh": {"verts": [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0], "uvs": [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
            "indices": [0, 1, 2, 0, 2, 3], "origin": [0.0, 0.0]},
        "textures": [], "blend_mode": "Normal", "tint": [1, 1, 1], "screenTint": [0, 0, 0],
        "emissionStrength": 1, "opacity": 1})
}

fn parameter(id: u64, name: &str, vec2: bool) -> Value {
    json!({"uuid": id, "name": name, "is_vec2": vec2, "min": [-1.0, if vec2 { -1.0 } else { 0.0 }], "max": [1.0, 1.0],
        "defaults": [0.0, 0.0], "axis_points": [[0.0, 0.5, 1.0], if vec2 { json!([0.0, 0.5, 1.0]) } else { json!([0.0]) }],
        "merge_mode": "Additive", "bindings": []})
}

/// Parts 4 and 5; parameters 7 (with a binding on part 4), 8 (2D) and two named Twin, one of them in a group.
fn session() -> Session {
    let mut first = parameter(7, "Head X", false);
    first["bindings"] = json!([{"node": 4, "param_name": "transform.t.x", "interpolate_mode": "Linear",
        "values": [[-1.0], [0.0], [1.0]], "isSet": [[true], [true], [true]]}]);
    let model = json!({
        "meta": {"name": "fixture", "version": "1.0-alpha"},
        "nodes": {"uuid": 1, "name": "Root", "type": "Node", "enabled": true, "zsort": 0.0,
            "transform": {"trans": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
            "lockToRoot": false, "pinToMesh": false, "children": [part(4, 0.0), part(5, 3.0)]},
        "param": [first, parameter(8, "Eyes", true), parameter(9, "Twin", false),
            {"groupUUID": 20, "name": "Group", "color": [1.0, 1.0, 1.0], "children": [parameter(10, "Twin", false)]}],
        "physics": {}, "automation": [], "animations": {},
    });
    let mut session = Session::new();
    run(&mut session, json!({"op": "new", "model": model}));
    session
}

fn node<'a>(model: &'a Value, id: u64) -> &'a Value {
    model["nodes"]["children"].as_array().unwrap().iter().find(|node| node["uuid"] == id).unwrap()
}

fn pose_revision(session: &mut Session) -> Value {
    session.with_caller(Caller::api(""), |session| run(session, json!({"op": "history.summary"}))["poseRevision"].clone())
}

#[test]
fn a_batch_is_one_undo_step_and_a_later_edit_uses_an_earlier_result() {
    let mut session = session();
    let before = session.snapshot();
    let revision = before["revision"].as_u64().unwrap();
    let reply = call(&mut session, "edit_batch", json!({"label": "Add an eye", "expectedRevision": revision, "edits": [
        {"as": "eye", "tool": "node_create", "arguments": {"className": "Node", "parents": [4]}},
        {"tool": "node_rename", "arguments": {"id": {"$ref": "eye", "path": "/created/0/uuid"}, "name": "Eye L"}},
        {"tool": "NodeCommand_MoveNode",
            "arguments": {"context": {"nodes": [{"$ref": "eye", "path": "/created/0/uuid"}]}, "parent": 5}},
    ]})).unwrap();
    let after = session.snapshot();
    assert_eq!((&reply["committed"], &reply["revision"]), (&json!(true), &json!(revision + 1)), "{reply}");
    assert_eq!(reply["poseRevision"], pose_revision(&mut session));
    assert_eq!(after["revision"], revision + 1);
    let eye = &node(&after["model"], 5)["children"][0];
    assert_eq!(eye["name"], "Eye L");
    assert_eq!(reply["results"][0]["as"], "eye");
    assert_eq!(reply["results"][0]["result"]["created"][0]["uuid"], eye["uuid"]);
    assert_eq!(reply["results"][1]["tool"], "node_rename");
    for row in reply["results"].as_array().unwrap() {
        assert!(row["result"].get("model").is_none() && row["result"].get("revision").is_none(), "{row}");
    }
    let history = &after["history"];
    assert_eq!(history["count"].as_u64(), before["history"]["count"].as_u64().map(|count| count + 1));
    assert_eq!(history["states"].as_array().unwrap().last().unwrap()["label"], "edit.batch: Add an eye");
    assert_eq!(run(&mut session, json!({"op": "undo"}))["model"], before["model"]);
    assert_eq!(run(&mut session, json!({"op": "redo"}))["model"], after["model"]);
}

#[test]
fn the_results_do_not_repeat_the_snapshot_an_edit_answers_with() {
    let mut session = session();
    call(&mut session, "animation_create", json!({"name": "Idle"})).unwrap();
    let snapshot = call(&mut session, "animation_frame_step", json!({"name": "Idle", "keyframes": [{"frame": 0, "value": 2}]})).unwrap();
    assert!(snapshot["model"].is_object(), "the tool answers with a snapshot outside a batch");
    let reply = batch(&mut session, json!([{"tool": "animation_frame_step", "arguments": {"name": "Idle", "keyframes": []}}])).unwrap();
    assert_eq!(reply["results"][0]["result"], json!({}), "a snapshot key is missing from SNAPSHOT_KEYS");
}

#[test]
fn a_modern_client_gets_short_nodes_and_a_reference_still_reads_a_long_result() {
    let mut session = session();
    let modern = Caller::mcp(Some("2025-11-25"), "agent");
    session.with_caller(modern, |session| {
        call(session, "node_move", json!({"nodes": [5], "parent": 4})).unwrap();
        call(session, "node_copy", json!({"nodes": [4]})).unwrap();
        let reply = batch(session, json!([{"tool": "node_paste", "arguments": {"parent": 1}}])).unwrap();
        let pasted = &reply["results"][0]["result"]["created"][0];
        assert_eq!(pasted["childCount"], 1, "{reply}");
        assert!(pasted.get("children").is_none() && pasted.get("mesh").is_none(), "{reply}");
        // Longer than a modern client gets without asking for it.
        let name = "x".repeat(300_000);
        batch(session, json!([
            {"as": "made", "tool": "parameter_create", "arguments": {"name": name, "dimensions": 1}},
            {"tool": "parameter_rename", "arguments": {"id": {"$ref": "made", "path": "/uuid"}, "name": "Found"}},
        ])).unwrap();
    });
    let parameters = run(&mut session, json!({"op": "parameters"}));
    assert_eq!(parameters.as_array().unwrap().last().unwrap()["name"], "Found");
}

#[test]
fn a_batch_answers_as_briefly_as_its_caller_asks() {
    let mut session = session();
    let edits = json!([
        {"as": "first", "tool": "node_transform", "arguments": {"id": 4, "translation": [2.0, 0.0, 0.0]}},
        {"as": "second", "tool": "node_transform", "arguments": {"id": 5, "translation": [4.0, 0.0, 0.0]}},
        {"tool": "node_property_set", "arguments": {"id": 4, "property": "opacity", "value": 1}},
        {"tool": "node_transform", "arguments": {"id": 5, "translation": [5.0, 0.0, 0.0]}},
        {"tool": "parameter_rename", "arguments": {"id": 8, "name": "Gaze"}},
        {"tool": "node_create", "arguments": {"className": "Node", "parents": [4]}},
        {"as": "last", "tool": "node_transform", "arguments": {"id": 4, "translation": [3.0, 0.0, 0.0]}},
    ]);
    session.with_caller(Caller::mcp(Some("2025-11-25"), "agent"), |session| {
        let mut rows = |arguments: Value| call(session, "edit_batch", arguments).unwrap()["results"].clone();
        let brief = rows(json!({"edits": edits}));
        let listed: Vec<&Value> = brief.as_array().unwrap().iter().map(|row| &row["index"]).collect();
        assert_eq!(listed, [0, 1, 5, 6], "an edit that only repeats what was there says nothing: {brief}");
        assert!(brief[2]["result"]["created"][0]["uuid"].is_u64(), "{brief}");
        for (row, x) in [(0, 2.0), (1, 4.0), (3, 3.0)] {
            let node = &brief[row]["result"];
            assert_eq!(node["transform"]["trans"][0], x, "a short node shows what its edit changed: {brief}");
            assert!(node.get("mesh").is_none() && node.get("opacity").is_none(), "and nothing else: {node}");
        }
        let full = rows(json!({"edits": edits, "reply": "full"}));
        assert!(full[0]["result"]["mesh"].is_object(), "{full}");
        assert_eq!(full.as_array().unwrap().len(), 7, "{full}");
        // Longer than a modern client gets without asking for it.
        let long = json!([{"tool": "parameter_create", "arguments": {"name": "x".repeat(300_000), "dimensions": 1}}]);
        assert_eq!(rows(json!({"edits": long, "reply": "full"}))[0]["result"]["name"].as_str().unwrap().len(), 300_000);
    });
    let old = batch(&mut session, edits).unwrap();
    assert!(old["results"][0]["result"]["mesh"].is_object(), "an old client gets the answers of single calls: {old}");
}

/// Every value at a path of what the client is shown can be used by a later edit, and so can the rest of the result.
#[test]
fn a_reference_reads_the_result_that_the_client_sees() {
    let mut session = session();
    session.with_caller(Caller::mcp(Some("2025-11-25"), "agent"), |session| {
        let made = json!({"as": "made", "tool": "parameter_create", "arguments": {"name": "Smile", "dimensions": 1}});
        let shown = batch(session, json!([made])).unwrap()["results"][0]["result"].clone();
        run(session, json!({"op": "undo"}));
        assert!(shown["id"].is_u64(), "{shown}");
        for path in ["/id", "/uuid"] {
            let rename = json!({"tool": "parameter_rename", "arguments": {"id": {"$ref": "made", "path": path}, "name": "Grin"}});
            let reply = batch(session, json!([made, rename])).unwrap();
            assert_eq!((&reply["edits"], reply["results"].as_array().unwrap().len()), (&json!(2), 1), "{path}: {reply}");
            run(session, json!({"op": "undo"}));
            assert!(reply["results"][0]["result"].get("bindings").is_none_or(|bindings| !bindings.is_array()),
                "the client still gets the short form: {reply}");
        }
        let missing = json!({"tool": "parameter_rename", "arguments": {"id": {"$ref": "made", "path": "/nothing"}, "name": "x"}});
        let error = batch(session, json!([made, missing])).unwrap_err();
        assert!(error.contains("; it has ") && error.contains("/id") && error.contains("/name"), "{error}");
    });
}

/// Fills every clipboard and a preview, so that a lost one shows.
fn busy_session() -> Session {
    let mut session = session();
    for request in [
        json!({"op": "animation.create", "name": "Idle"}),
        json!({"op": "animation.key.set", "name": "Idle", "parameter": 7, "axis": 0, "frame": 0, "value": -1.0}),
        json!({"op": "animation.key.set", "name": "Idle", "parameter": 7, "axis": 0, "frame": 10, "value": 1.0}),
        json!({"op": "node.rename", "id": 4, "name": "Undone"}),
        json!({"op": "undo"}),
        json!({"op": "node.copy", "nodes": [5]}),
        json!({"op": "mesh.copy", "id": 4}),
        json!({"op": "parameter.copy", "id": 7}),
        json!({"op": "binding.copy", "parameter": 7, "key": [0, 0]}),
        json!({"op": "animation.key.copy", "name": "Idle", "parameter": 7, "frame": 10}),
        json!({"op": "view.add"}),
        json!({"op": "value.set", "id": 8, "value": [0.25, -0.5]}),
        json!({"op": "view.select", "id": 1}),
        json!({"op": "value.set", "id": 8, "value": [0.5, 0.75]}),
        json!({"op": "animation.record.start", "name": "Idle"}),
        json!({"op": "value.set", "id": 9, "value": [0.5, 0.0]}),
        json!({"op": "animation.seek", "name": "Idle", "frame": 5}),
    ] {
        run(&mut session, request);
    }
    session
}

fn state(session: &mut Session) -> Value {
    json!([session.snapshot(), run(session, json!({"op": "animation.record.status"}))["samples"],
        run(session, json!({"op": "bounds"}))])
}

#[test]
fn a_batch_that_fails_in_the_middle_leaves_everything_as_it_was() {
    let mut session = busy_session();
    let before = state(&mut session);
    assert_eq!(before[0]["canRedo"], true);
    assert_eq!(before[0]["animation"]["frame"], 5.0);
    let edits = json!([
        {"tool": "mesh_paste", "arguments": {"id": 5}},
        {"tool": "node_cut", "arguments": {"nodes": [4]}},
        {"tool": "parameter_delete", "arguments": {"id": 8}},
        {"tool": "animation_record_stop", "arguments": {}},
        {"tool": "node_rename", "arguments": {"id": 999, "name": "nobody"}},
    ]);
    let refusal = batch(&mut session, edits.clone()).unwrap_err();
    assert_eq!(refusal, "edit 4 (node_rename): node 999 was not found");
    assert_eq!(state(&mut session), before);

    // The same edits without the last one do change each of these.
    let mut good = edits;
    good.as_array_mut().unwrap().pop();
    batch(&mut session, good).unwrap();
    let after = session.snapshot();
    assert_eq!(after["clipboard"][0]["source"], 4, "the cut reached the session's clipboard: {}", after["clipboard"]);
    assert_eq!(node(&after["model"], 5)["mesh"]["indices"].as_array().unwrap().len(), 12);
    assert_eq!(run(&mut session, json!({"op": "animation.record.status"}))["recording"], false);
    assert!(after["values"].get("8").is_none());
    let empty = call(&mut session, "mesh_paste", json!({"id": 5})).unwrap_err();
    assert!(empty.contains("clipboard"), "the paste in the batch consumed the clipboard: {empty}");
}

/// Runs `edits` one by one on one session of `make` and as a batch on another. Both have to end up the same, history aside.
fn assert_same_as_single_calls(make: &dyn Fn() -> Session, edits: &[(&str, Value)]) {
    let (mut single, mut together) = (make(), make());
    for (tool, arguments) in edits {
        call(&mut single, tool, arguments.clone()).unwrap();
    }
    let edits: Value = edits.iter().map(|(tool, arguments)| json!({"tool": tool, "arguments": arguments})).collect();
    batch(&mut together, edits.clone()).unwrap();
    let seen = |session: &mut Session| {
        let now = state(session);
        // What the next paste and the other view show depends on what the edits left there.
        let paste = session.handle_request(&json!({"op": "node.paste", "parent": 1}));
        session.handle_request(&json!({"op": "view.select", "id": 2}));
        let mut snapshots = [now[0].clone(), session.snapshot()];
        for snapshot in &mut snapshots {
            snapshot["history"] = Value::Null;
            snapshot["revision"] = Value::Null;
        }
        json!([snapshots, now[2], paste])
    };
    assert_eq!(seen(&mut together), seen(&mut single), "{edits}");
}

#[test]
fn a_batch_does_what_its_edits_do_one_by_one() {
    let make = || {
        let mut session = busy_session();
        run(&mut session, json!({"op": "animation.seek", "name": "Idle", "frame": 8}));
        session
    };
    for edits in [
        &[("animation_key_add", json!({"name": "Idle", "parameter": 7, "frame": 7}))][..],
        &[("animation_key_paste", json!({"name": "Idle", "parameter": 7, "frame": 20}))],
        &[("parameter_set_all_defaults", json!({}))],
        &[("binding_paste", json!({"parameter": 7, "key": [2, 0]}))],
        &[("parameter_paste", json!({"id": 9}))],
        &[("node_paste", json!({"parent": 1}))],
        &[("node_cut", json!({"nodes": [4]}))],
        &[("mesh_paste", json!({"id": 5})), ("node_rename", json!({"id": 5, "name": "Pasted"}))],
    ] {
        assert_same_as_single_calls(&make, edits);
    }
    // The first copy: the clipboard was empty.
    assert_same_as_single_calls(&session, &[("node_cut", json!({"nodes": [4]}))]);

    // The new parameter gets the UUID of the deleted one, but not its value in the other view.
    let create = json!({"dimensions": 2, "name": "New"});
    let with_parameter = || {
        let mut session = session();
        assert_eq!(call(&mut session, "parameter_create", create.clone()).unwrap()["uuid"], 2);
        for request in [json!({"op": "view.add"}), json!({"op": "value.set", "id": 2, "value": [0.5, 0.5]}), json!({"op": "view.select", "id": 1})] {
            run(&mut session, request);
        }
        session
    };
    assert_same_as_single_calls(&with_parameter, &[("parameter_delete", json!({"id": 2})), ("parameter_create", create.clone())]);
}

#[test]
fn a_deform_that_changes_only_the_pose_shows_it() {
    let make = || {
        let mut session = busy_session();
        let create = |session: &mut Session, request: Value| run(session, request)["created"][0]["uuid"].as_u64().unwrap();
        let rig = create(&mut session, json!({"op": "node.create", "className": "DepthRigRoot"}));
        let bone = create(&mut session, json!({"op": "node.create", "className": "DepthBone", "parents": [rig],
            "restHead": [0.0, 0.0, 0.0], "restTail": [0.0, 2.0, 0.0]}));
        let grid = create(&mut session, json!({"op": "node.create", "className": "GridDeformer"}));
        for request in [
            json!({"op": "deformer.define_grid", "nodes": [grid], "axisX": [0.0, 1.0], "axisY": [0.0, 1.0, 2.0]}),
            json!({"op": "rig.add_source", "root": rig, "target": grid, "bone": bone}),
            json!({"op": "binding.set_trs", "parameter": 7, "nodes": [bone], "key": [2, 0], "translation": [4.0, 0.0]}),
            json!({"op": "rig.apply_deform", "root": rig, "parameter": 7, "values": {"7": [1.0, 0.0]}}),
            json!({"op": "value.set", "id": 7, "value": [0.0, 0.0]}),
            json!({"op": "animation.seek", "name": "Idle", "frame": 8}),
        ] {
            run(&mut session, request);
        }
        session
    };
    let rig = make().snapshot()["model"]["nodes"]["children"].as_array().unwrap().iter()
        .find(|node| node["type"] == "DepthRigRoot").unwrap()["uuid"].clone();
    let deform = json!({"root": rig, "parameter": 7, "values": {"7": [1.0, 0.0]}});
    let mut session = make();
    let revision = session.snapshot()["revision"].clone();
    assert_eq!(batch(&mut session, json!([{"tool": "rig_apply_deform", "arguments": deform}])).unwrap()["revision"], revision);
    assert_same_as_single_calls(&make, &[("rig_apply_deform", deform)]);
}

#[test]
fn a_batch_keeps_to_the_lock_of_the_default_forms() {
    let mut session = session();
    run(&mut session, json!({"op": "default_form.lock.set", "locked": true}));
    let before = session.snapshot();
    let edit = json!({"parameter": 7, "nodes": [4], "key": [1, 0], "translation": [3.0, 0.0]});
    let refusal = call(&mut session, "binding_set_trs", edit.clone()).unwrap_err();
    assert!(refusal.contains("locked"), "{refusal}");
    assert_eq!(batch(&mut session, json!([{"tool": "binding_set_trs", "arguments": edit}])).unwrap_err(),
        format!("edit 0 (binding_set_trs): {refusal}"));
    assert_eq!(session.snapshot(), before);
}

#[test]
fn a_batch_reads_the_depth_layers_and_gives_them_back() {
    let mut session = session();
    let grid = run(&mut session, json!({"op": "node.create", "className": "GridDeformer"}))["created"][0]["uuid"].clone();
    run(&mut session, json!({"op": "deformer.define_grid", "nodes": [grid], "axisX": [0.0, 1.0], "axisY": [0.0, 1.0]}));
    let png = directory().join("near.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255; 4])).save(&png).unwrap();
    run(&mut session, json!({"op": "depth.draw.load_png", "path": png}));
    run(&mut session, json!({"op": "depth.draw.binding.update", "layer": "near", "target": grid}));
    let before = session.snapshot();
    let apply = json!({"tool": "depth_draw_apply", "arguments": {"target": grid}});
    batch(&mut session, json!([apply, {"tool": "node_delete", "arguments": {"nodes": [999]}}])).unwrap_err();
    assert_eq!(session.snapshot(), before);
    let reply = batch(&mut session, json!([apply])).unwrap();
    assert_eq!(reply["results"][0]["result"]["depths"].as_array().unwrap().len(), 4, "{reply}");
    assert_eq!(session.snapshot()["depthDraw"], before["depthDraw"]);
}

#[test]
fn a_failed_batch_keeps_the_mesh_clipboard_for_a_paste() {
    let mut session = busy_session();
    batch(&mut session, json!([{"tool": "mesh_paste", "arguments": {"id": 5}}, {"tool": "node_delete", "arguments": {"nodes": [999]}}]))
        .unwrap_err();
    call(&mut session, "mesh_paste", json!({"id": 5})).unwrap();
}

fn write_json(path: &Path, value: Value) -> String {
    std::fs::write(path, value.to_string()).unwrap();
    path.to_str().unwrap().to_owned()
}

/// A CAN3 with one keyed curve of ParamTest, saved in `folder`; the scene and resource it uses.
fn can3(session: &mut Session, folder: &Path) -> (String, String, String) {
    let revision = |session: &Session| session.snapshot()["revision"].clone();
    let expected = revision(session);
    run(session, json!({"op": "live2d.animation.create", "name": "Clip", "fps": 30, "durationFrames": 60, "expectedRevision": expected}));
    let expected = revision(session);
    let resource = run(session, json!({"op": "live2d.animation.resource.add", "modelPath": CMO3, "expectedRevision": expected}))["resourceGuid"].clone();
    let scene = session.snapshot()["model"]["scenes"][0]["guid"].clone();
    let expected = revision(session);
    run(session, json!({"op": "live2d.animation.track.add", "sceneGuid": scene, "resourceGuid": resource, "name": "Model", "expectedRevision": expected}));
    let track = session.snapshot()["model"]["scenes"][0]["tracks"][0]["guid"].clone();
    let expected = revision(session);
    run(session, json!({"op": "live2d.animation.curve.add", "sceneGuid": scene, "trackGuid": track, "modelPath": CMO3,
        "parameterId": "ParamTest", "expectedRevision": expected}));
    let curve = session.snapshot()["model"]["scenes"][0]["tracks"][0]["parameterCurves"][0]["id"].clone();
    for (frame, value) in [(0, -1.0), (30, 1.0)] {
        let expected = revision(session);
        run(session, json!({"op": "live2d.animation.key.add", "sceneGuid": scene, "trackGuid": track, "curveId": curve,
            "anchorFrame": frame, "value": value, "expectedRevision": expected}));
    }
    let path = folder.join("clip.can3").to_str().unwrap().to_owned();
    run(session, json!({"op": "save", "path": path}));
    let text = |value: Value| value.as_str().unwrap().to_owned();
    (path, text(scene), text(resource))
}

#[test]
fn a_failed_batch_leaves_the_playback_of_a_cmo3_as_it_was() {
    let folder = directory();
    let mut session = Session::new();
    let (animation, scene, resource) = can3(&mut session, &folder);
    run(&mut session, json!({"op": "open", "path": CMO3}));
    let motion = write_json(&folder.join("m.motion3.json"), json!({"Version": 3,
        "Meta": {"Duration": 2.0, "Fps": 30.0, "Loop": true, "AreBeziersRestricted": true, "CurveCount": 1,
            "TotalSegmentCount": 1, "TotalPointCount": 2, "UserDataCount": 0, "TotalUserDataSize": 0},
        "Curves": [{"Target": "Parameter", "Id": "ParamTest", "Segments": [0, -0.5, 0, 2, 0.5]}]}));
    let expression = write_json(&folder.join("e.exp3.json"), json!({"Type": "Live2D Expression",
        "Parameters": [{"Id": "ParamTest", "Value": 0.25, "Blend": "Add"}]}));
    for request in [
        json!({"op": "motion3.import", "name": "m", "path": motion}),
        json!({"op": "live2d.expression.import", "name": "e", "path": expression}),
        json!({"op": "live2d.expression.apply", "name": "e"}),
        json!({"op": "live2d.animation.attach", "path": animation, "resourceGuid": resource}),
        json!({"op": "live2d.animation.seek", "sceneGuid": scene, "frame": 20}),
    ] {
        run(&mut session, request);
    }
    let failing = json!([
        {"tool": "motion3_fade_set", "arguments": {"name": "m", "fadeIn": 0.5}},
        {"tool": "live2d_physics3_edit", "arguments": {"field": "fps", "value": 30}},
        {"tool": "live2d_physics3_edit", "arguments": {"group": 0, "field": "name", "value": "Hair"}},
        {"tool": "live2d_rename", "arguments": {"guid": "nobody", "name": "x"}},
    ]);
    for playing in ["an attached scene", "a motion"] {
        let before = session.snapshot();
        assert_eq!(before["nativePlayback"]["active"].is_null(), playing == "a motion");
        assert_eq!(before["motion3"].is_null(), playing != "a motion");
        assert_eq!(before["nativePlayback"]["expressionName"], "e");
        let refusal = batch(&mut session, failing.clone()).unwrap_err();
        assert!(refusal.starts_with("edit 3 (live2d_rename): "), "{refusal}");
        assert_eq!(session.snapshot(), before, "while {playing} plays");
        run(&mut session, json!({"op": "motion3.seek", "name": "m", "time": 1.5}));
    }

    // A clip on a CMO3 lives in the session, so this batch keeps its edit without an undo step.
    let before = session.snapshot();
    let reply = batch(&mut session, json!([failing[0]])).unwrap();
    let after = session.snapshot();
    assert_eq!((&reply["committed"], &reply["revision"]), (&json!(true), &before["revision"]));
    assert_eq!(after["motion3Library"]["m"]["Meta"]["FadeInTime"], 0.5);
    assert_eq!((&after["history"], &after["motion3"]), (&before["history"], &before["motion3"]));

    // The edits that need `expectedRevision` get the revision of the batch.
    let reply = batch(&mut session, json!([failing[1], failing[2]])).unwrap();
    let edited = session.snapshot();
    assert_eq!(reply["revision"].as_u64(), before["revision"].as_u64().map(|revision| revision + 1));
    let physics = edited["model"]["physicsSource"].as_str().unwrap();
    assert!(physics.contains(">30</i>") && physics.contains(">Hair</s>"), "{physics}");
    assert_eq!(edited["motion3"]["name"], "m", "the motion stays on its frame after an edit");
    assert_eq!(run(&mut session, json!({"op": "undo"}))["model"], before["model"]);
}

#[test]
fn a_value_that_an_edit_put_out_of_its_range_stays_gone() {
    let mut session = Session::new();
    run(&mut session, json!({"op": "open", "path": CMO3}));
    run(&mut session, json!({"op": "live2d.parameter.set", "parameterId": "ParamTest", "value": 1.0}));
    let guid = session.snapshot()["model"]["parameters"][0]["guid"].clone();
    let limit = |maximum: f64| json!({"tool": "live2d_parameter_edit", "arguments": {"guid": guid, "maximum": maximum}});
    batch(&mut session, json!([limit(0.5), limit(1.0)])).unwrap();
    assert_eq!(session.snapshot()["values"]["ParamTest"], 0.0);
}

#[test]
fn a_batch_gives_the_attached_model_of_a_can3_back() {
    let folder = directory();
    let mut session = Session::new();
    let (_, scene, resource) = can3(&mut session, &folder);
    run(&mut session, json!({"op": "live2d.model.attach", "path": CMO3, "resourceGuid": resource}));
    run(&mut session, json!({"op": "live2d.animation.seek", "sceneGuid": scene, "frame": 20}));
    let before = session.snapshot();
    assert!(before["values"]["ParamTest"].is_number());
    let edit = json!({"tool": "live2d_animation_scene_set", "arguments": {"sceneGuid": scene, "name": "Renamed"}});
    let refusal = batch(&mut session, json!([edit, {"tool": "live2d_animation_scene_set", "arguments": {"sceneGuid": "nobody", "name": "x"}}]));
    assert!(refusal.unwrap_err().starts_with("edit 1 "));
    assert_eq!(session.snapshot(), before);
    batch(&mut session, json!([edit])).unwrap();
    let after = session.snapshot();
    assert_eq!(after["model"]["scenes"][0]["name"], "Renamed");
    assert_eq!(after["nativePlayback"]["modelPath"], before["nativePlayback"]["modelPath"]);
    assert_eq!(call(&mut session, "values_set", json!({"values": {"ParamTest": 0.5}})).unwrap()["values"], json!({"ParamTest": 0.5}));
}

#[test]
fn a_batch_is_checked_before_its_first_edit_runs() {
    let mut session = session();
    let before = session.snapshot();
    let rename = json!({"as": "a", "tool": "node_rename", "arguments": {"id": 4, "name": "New"}});
    for (edit, message) in [
        (json!({"tool": "no_such_tool"}), "edit 1 (no_such_tool): unknown tool: no_such_tool"),
        (json!({"tool": "node_renam"}), "edit 1 (node_renam): unknown tool: node_renam (did you mean node_rename?)"),
        (json!({"tool": "undo"}), "edit 1 (undo): this tool is not a document edit that a batch can run"),
        (json!({"tool": "EditCommand_Redo"}), "edit 1 (EditCommand_Redo): this tool is not a document edit that a batch can run"),
        (json!({"tool": "history_goto", "arguments": {"index": 0}}), "edit 1 (history_goto): this tool is not a document edit that a batch can run"),
        (json!({"tool": "deform_continue"}), "edit 1 (deform_continue): this tool is not a document edit that a batch can run"),
        (json!({"tool": "edit_batch", "arguments": {"edits": []}}), "edit 1 (edit_batch): this tool is not a document edit that a batch can run"),
        (json!({"tool": "deformer_accept_recognition"}),
            "edit 1 (deformer_accept_recognition): this tool is not a document edit that a batch can run"),
        (json!({"tool": "save", "arguments": {"path": "/x"}}), "edit 1 (save): this tool is not a document edit that a batch can run"),
        (json!({"tool": "value_set", "arguments": {"id": 7, "value": [0, 0]}}), "edit 1 (value_set): this tool is not a document edit that a batch can run"),
        (json!({"tool": "editor_flip_pairing_save"}), "edit 1 (editor_flip_pairing_save): this tool is not a document edit that a batch can run"),
        (json!({"tool": "node_rename", "arguments": {"id": 4}}), "edit 1 (node_rename): missing required argument(s) for node_rename: name"),
        (json!({"tool": "node_rename", "arguments": {"id": 4, "name": "x", "expectedRevision": 1}}),
            "edit 1 (node_rename): give expectedRevision to edit_batch, not to an edit"),
        (json!({"tool": "node_rename", "arguments": 4}), "edit 1 (node_rename): tool arguments must be an object"),
        (json!({"tool": "node_rename", "args": {}}), "edit 1 (node_rename): unknown key args: an edit has as, tool and arguments"),
        (json!({"as": "a", "tool": "node_rename", "arguments": {"id": 4, "name": "x"}}), "edit 1 (node_rename): as a is used twice"),
        (json!({"as": "1a", "tool": "node_rename", "arguments": {"id": 4, "name": "x"}}),
            "edit 1 (node_rename): as must be a letter and up to 31 more letters, digits or _"),
        (json!({"as": "b", "tool": "node_rename", "arguments": {"id": {"$ref": "b"}, "name": "x"}}),
            "edit 1 (node_rename): $ref must be the as of an earlier edit"),
        (json!({"tool": "node_rename", "arguments": {"id": {"$ref": "a", "pth": "/id"}, "name": "x"}}),
            "edit 1 (node_rename): a reference is an object with $ref and an optional path string"),
    ] {
        assert_eq!(batch(&mut session, json!([rename, edit])).unwrap_err(), message);
        assert_eq!(session.snapshot(), before, "{message}");
    }
    let missing = json!({"tool": "node_rename", "arguments": {"id": {"$ref": "a", "path": "/nothing"}, "name": "x"}});
    assert_eq!(batch(&mut session, json!([rename, missing])).unwrap_err(),
        "edit 1 (node_rename): the result of a has nothing at the path of this $ref; it has /childCount, /enabled, /name, /type, /uuid");
    assert_eq!(batch(&mut session, json!(vec![rename.clone(); 257])).unwrap_err(), "edits must be an array of 1 to 256 edits");
    assert_eq!(batch(&mut session, json!([])).unwrap_err(), "edits must be an array of 1 to 256 edits");
    let long = call(&mut session, "edit_batch", json!({"label": "x".repeat(81), "edits": [rename]}));
    assert_eq!(long.unwrap_err(), "label must be a text of 1 to 80 characters");
    let stale = call(&mut session, "edit_batch", json!({"expectedRevision": 999, "edits": [rename]}));
    assert!(stale.unwrap_err().ends_with("revision conflict"));
    assert_eq!(session.snapshot(), before);
}

#[test]
fn a_dry_run_and_a_batch_without_a_net_change_leave_no_undo_step() {
    let mut session = session();
    let before = session.snapshot();
    let there = json!({"tool": "node_rename", "arguments": {"id": 4, "name": "Other"}});
    let reply = call(&mut session, "edit_batch", json!({"dryRun": true, "edits": [there]})).unwrap();
    assert_eq!((&reply["committed"], &reply["revision"]), (&json!(false), &before["revision"]));
    assert_eq!(reply["results"].as_array().unwrap().len(), 1);
    assert_eq!(session.snapshot(), before);
    let back = json!({"tool": "node_rename", "arguments": {"id": 4, "name": "Quad 4"}});
    let reply = batch(&mut session, json!([there, back])).unwrap();
    assert_eq!((&reply["committed"], &reply["revision"]), (&json!(true), &before["revision"]));
    assert_eq!(session.snapshot(), before);
}

#[test]
fn an_edit_that_an_earlier_edit_of_the_batch_allows_is_kept() {
    let mut session = busy_session();
    run(&mut session, json!({"op": "animation.freeze.set", "name": "Idle", "frame": 0, "mark": "all"}));
    let key = json!({"tool": "animation_key_set", "arguments": {"name": "Idle", "parameter": 7, "axis": 0, "frame": 10, "value": 0.25}});
    assert!(batch(&mut session, json!([key])).unwrap_err().contains("frozen"));
    let free = json!({"tool": "animation_freeze_set", "arguments": {"name": "Idle", "frame": null}});
    batch(&mut session, json!([free, key])).unwrap();
    let keys = &session.snapshot()["model"]["animations"]["Idle"]["lanes"][0]["keyframes"];
    assert_eq!(keys[1]["value"], 0.25);
}

#[test]
fn a_speech_analysis_goes_on_through_a_failed_and_a_kept_batch() {
    let mut session = session();
    let wav = directory().join("voice.wav");
    std::fs::write(&wav, [&b"RIFF\x24\0\0\0WAVEfmt "[..], &[0; 32]].concat()).unwrap();
    let job = run(&mut session, json!({"op": "animation.motionsync.start", "path": wav}))["job"].clone();
    let rename = json!({"tool": "node_rename", "arguments": {"id": 4, "name": "New"}});
    batch(&mut session, json!([rename, {"tool": "node_delete", "arguments": {"nodes": [999]}}])).unwrap_err();
    run(&mut session, json!({"op": "animation.motionsync.status", "job": job}));
    batch(&mut session, json!([rename])).unwrap();
    run(&mut session, json!({"op": "animation.motionsync.status", "job": job}));
}

#[test]
fn a_batch_finishes_the_deform_refresh_its_edits_start() {
    let mut session = session();
    let create = |session: &mut Session, request: Value| run(session, request)["created"][0]["uuid"].as_u64().unwrap();
    let rig = create(&mut session, json!({"op": "node.create", "className": "DepthRigRoot"}));
    let bone = create(&mut session, json!({"op": "node.create", "className": "DepthBone", "parents": [rig],
        "restHead": [0.0, 0.0, 0.0], "restTail": [0.0, 100.0, 0.0]}));
    let grid = create(&mut session, json!({"op": "node.create", "className": "GridDeformer"}));
    let axis = |count: u32| (0..count).map(|i| f64::from(i) * 0.01).collect::<Vec<_>>();
    for request in [
        json!({"op": "deformer.define_grid", "nodes": [grid], "axisX": axis(400), "axisY": axis(500)}),
        json!({"op": "rig.add_source", "root": rig, "target": grid, "bone": bone}),
        json!({"op": "binding.set_trs", "parameter": 7, "nodes": [bone], "key": [2, 0], "translation": [4.0, 0.0]}),
    ] {
        run(&mut session, request);
    }
    while run(&mut session, json!({"op": "deform.continue"}))["pending"] == true {}
    let before = session.snapshot();
    let mut twin = Session::new();
    run(&mut twin, json!({"op": "new", "model": before["model"]}));
    let shift = json!({"id": bone, "translation": [12.0, 0.0, 0.0]});
    batch(&mut session, json!([{"tool": "node_transform", "arguments": shift}, {"tool": "node_rename", "arguments": {"id": bone, "name": "B"}}]))
        .unwrap();
    let after = session.snapshot();
    assert_eq!(after["deformPending"], false);
    assert_eq!(after["revision"].as_u64(), before["revision"].as_u64().map(|revision| revision + 1));

    run(&mut twin, json!({"op": "node.transform", "id": bone, "translation": [12.0, 0.0, 0.0]}));
    assert_eq!(twin.snapshot()["deformPending"], true, "one call leaves a refresh to continue");
    assert_eq!(batch(&mut twin, json!([{"tool": "node_rename", "arguments": {"id": bone, "name": "B"}}])).unwrap_err(),
        "a deform refresh is still pending");
    while run(&mut twin, json!({"op": "deform.continue"}))["pending"] == true {}
    run(&mut twin, json!({"op": "node.rename", "id": bone, "name": "B"}));
    assert_eq!(twin.snapshot()["model"], after["model"]);
}

#[test]
fn values_set_sets_all_values_or_none() {
    let mut session = session();
    let before = session.snapshot();
    let pose = pose_revision(&mut session).as_u64().unwrap();
    let reply = call(&mut session, "values_set", json!({"values": {"Head X": 0.5, "8": [0.25, -7], "9": 3}})).unwrap();
    assert_eq!(reply, json!({"revision": before["revision"], "poseRevision": pose + 1,
        "values": {"7": 0.5, "8": [0.25, -1.0], "9": 1.0}}));
    let after = session.snapshot();
    assert_eq!((&after["values"]["7"], &after["values"]["8"]), (&json!([0.5, 0.0]), &json!([0.25, -1.0])));
    assert_eq!((&after["model"], &after["history"]), (&before["model"], &before["history"]));
    for (values, message) in [
        (json!({"Head X": 0.0, "Twin": 1}), "2 parameters are named Twin: use a UUID"),
        (json!({"Head X": 0.0, "Nose": 1}), "parameter Nose was not found; the document has Eyes, Twin, Head X"),
        (json!({"Head X": 0.0, "Group": 1}), "parameter Group was not found; the document has Eyes, Twin, Head X"),
        (json!({"Head X": [0.0, 0.0]}), "the value of Head X must be a number"),
        (json!({"Eyes": 0.0}), "the value of Eyes must be [x, y]"),
        (json!({"Head X": 0.0, "7": 1.0}), "parameter 7 is given twice"),
        (json!({}), "values must be an object with 1 to 1024 parameters"),
    ] {
        assert_eq!(call(&mut session, "values_set", json!({"values": values})).unwrap_err(), message);
        assert_eq!(session.snapshot(), after, "{message}");
    }
    let stale = call(&mut session, "values_set", json!({"values": {"7": 0}, "expectedRevision": 999}));
    assert!(stale.unwrap_err().ends_with("revision conflict"));
    assert_eq!(session.snapshot(), after);
}

#[test]
fn values_set_leaves_the_same_preview_as_value_set() {
    let mut session = session();
    let create = |session: &mut Session, request: Value| run(session, request)["created"][0]["uuid"].as_u64().unwrap();
    // Parameter 7 drives both rigs, parameter 9 the first one alone.
    for parameters in [&[7, 9][..], &[7]] {
        let rig = create(&mut session, json!({"op": "node.create", "className": "DepthRigRoot"}));
        let bone = create(&mut session, json!({"op": "node.create", "className": "DepthBone", "parents": [rig],
            "restHead": [0.0, 0.0, 0.0], "restTail": [0.0, 2.0, 0.0]}));
        let grid = create(&mut session, json!({"op": "node.create", "className": "GridDeformer"}));
        run(&mut session, json!({"op": "deformer.define_grid", "nodes": [grid], "axisX": [0.0, 1.0], "axisY": [0.0, 1.0, 2.0]}));
        run(&mut session, json!({"op": "rig.add_source", "root": rig, "target": grid, "bone": bone}));
        for parameter in parameters {
            run(&mut session, json!({"op": "binding.set_trs", "parameter": parameter, "nodes": [bone], "key": [2, 0],
                "translation": [parameter, 0.0]}));
        }
    }
    for request in [
        json!({"op": "animation.create", "name": "Idle"}),
        json!({"op": "animation.record.start", "name": "Idle"}),
        json!({"op": "animation.seek", "name": "Idle", "frame": 1}),
    ] {
        run(&mut session, request);
    }
    call(&mut session, "values_set", json!({"values": {"Head X": 1.0, "9": 0.8}})).unwrap();
    let batch = session.snapshot();
    assert_eq!(batch["previewDeformation"].as_object().unwrap().len(), 2, "the pose moves the grid of each rig");
    assert_eq!(batch["animation"], Value::Null);
    run(&mut session, json!({"op": "value.set", "id": 7, "value": [1.0, 0.0]}));
    assert_ne!(session.snapshot(), batch, "the order of the parameters counts");
    run(&mut session, json!({"op": "value.set", "id": 9, "value": [0.8, 0.0]}));
    assert_eq!(session.snapshot(), batch);
    assert_eq!(run(&mut session, json!({"op": "animation.record.status"}))["samples"], 4);
}

#[test]
fn parameters_list_finds_a_parameter_without_its_bindings() {
    let mut session = session();
    call(&mut session, "values_set", json!({"values": {"8": [0.5, 0.25]}})).unwrap();
    let all = call(&mut session, "parameters_list", json!({})).unwrap();
    assert_eq!(all["total"], 4);
    assert_eq!(all["items"][0], json!({"id": 7, "name": "Head X", "dimensions": 1, "min": [-1.0], "max": [1.0],
        "default": [0.0], "value": [0.0], "bindings": 1}));
    assert_eq!(all["items"][1], json!({"id": 8, "name": "Eyes", "dimensions": 2, "min": [-1.0, -1.0], "max": [1.0, 1.0],
        "default": [0.0, 0.0], "value": [0.5, 0.25], "bindings": 0}));
    let twins = call(&mut session, "parameters_list", json!({"filter": "tWIN", "limit": 1})).unwrap();
    assert_eq!((&twins["total"], &twins["items"][0]["id"], twins["items"].as_array().unwrap().len()), (&json!(2), &json!(9), 1));
    assert_eq!(call(&mut session, "parameters_list", json!({"filter": "10"})).unwrap()["items"][0]["id"], 10);
    assert_eq!(call(&mut session, "parameters_list", json!({"limit": 0})).unwrap_err(), "limit must be 1 to 2000");

    run(&mut session, json!({"op": "open", "path": CMO3}));
    call(&mut session, "values_set", json!({"values": {"ParamTest": 5}})).unwrap();
    assert_eq!(call(&mut session, "parameters_list", json!({"filter": "paramtest"})).unwrap(), json!({"total": 1, "items": [
        {"id": "ParamTest", "name": "", "dimensions": 1, "min": [-1.0], "max": [1.0], "default": [0.0], "value": [1.0], "bindings": 0}]}));
    assert_eq!(call(&mut session, "values_set", json!({"values": {"ParamTest": 0, "ParamNo": 1}})).unwrap_err(),
        "parameter ParamNo was not found; the document has ParamTest");
    assert_eq!(session.snapshot()["values"]["ParamTest"], 1.0);
}

#[test]
fn animations_list_is_a_short_answer() {
    let mut session = busy_session();
    session.with_caller(Caller::mcp(Some("2025-11-25"), "agent"), |session| {
        let clips = call(session, "animations_list", json!({})).unwrap();
        assert_eq!((&clips["items"], &clips["total"]),
            (&json!([{"name": "Idle", "length": 60, "fps": 60.0, "lanes": 1}]), &json!(1)));
    });
    let missing = call(&mut session, "animation_seek", json!({"name": "Idel", "frame": 0})).unwrap_err();
    assert!(missing.contains("Idel") && missing.ends_with(" was not found"), "{missing}");
}

#[test]
fn a_refusal_names_the_closest_names_and_how_many_there_are() {
    let mut session = Session::new();
    for index in 0..14 {
        call(&mut session, "parameter_create", json!({"name": format!("ParamThing{index}"), "dimensions": 1})).unwrap();
    }
    call(&mut session, "parameter_create", json!({"name": "ParamEyeLOpen", "dimensions": 1})).unwrap();
    let error = call(&mut session, "values_set", json!({"values": {"ParamEyeOpen": 1}})).unwrap_err();
    assert!(error.starts_with("parameter ParamEyeOpen was not found; the document has ParamEyeLOpen, "), "{error}");
    assert!(error.ends_with(" and 5 more"), "{error}");
}

/// Questions in the words of somebody who does not know the names, each with the tool that answers it.
#[test]
fn tool_search_answers_the_questions_of_a_newcomer_with_its_first_two_items() {
    let mut session = Session::new();
    for (query, tool) in [
        ("make a character", "portrait_generate"),
        ("character generate", "portrait_generate"),
        ("export video", "export_video_start"),
        ("wave hand", "studio_motion"),
        ("start stream", "studio_broadcast"),
        ("undo the last change", "undo"),
        ("convert to Live2D", "live2d_convert_inx"),
        ("say something", "studio_say"),
        ("take a picture of the avatar", "studio_picture"),
        ("list the animations", "animations_list"),
        ("import a psd", "import_psd"),
        ("make the eyes blink", "animation_blink_set"),
        ("smile", "studio_motion"),
        ("hide a layer", "node_enabled_set"),
        ("delete a part", "node_delete"),
        ("add a parameter", "parameter_create"),
        ("save the project", "save"),
    ] {
        let found = call(&mut session, "tool_search", json!({"query": query})).unwrap();
        assert!(names(&found["items"])[..2].contains(&tool), "{query}: {:?}", names(&found["items"]));
    }
}

#[test]
fn tool_search_puts_common_editing_intents_and_explicit_reparenting_first() {
    let mut session = Session::new();
    for (query, tool) in [
        ("move a layer", "node_transform"),
        ("position the layer", "node_transform"),
        ("translate layers", "node_transform"),
        ("MOVE A LAYER", "node_transform"),
        ("move to a layer", "node_move"),
        ("move into a layer", "node_move"),
        ("move in a layer", "node_move"),
        ("set a parameter", "values_set"),
        ("change the colour of a part", "node_property_set"),
        ("reparent a layer", "node_move"),
        ("move a part under another part", "node_move"),
        ("node_move", "node_move"),
    ] {
        let found = call(&mut session, "tool_search", json!({"query": query})).unwrap();
        let ranked = names(&found["items"]);
        assert_eq!(ranked.first().copied(), Some(tool), "{query}: {ranked:?}");
    }
}

fn names(items: &Value) -> Vec<&str> {
    items.as_array().unwrap().iter().map(|item| item["name"].as_str().unwrap()).collect()
}

#[test]
fn tool_search_finds_a_tool_by_words_and_by_its_old_name() {
    let mut session = Session::new();
    let mut search = |arguments: Value| call(&mut session, "tool_search", arguments);
    let rename = search(json!({"query": "rename a node"})).unwrap();
    assert_eq!(rename["items"][0]["name"], "node_rename");
    assert_eq!(rename["items"][0]["required"], json!(["id", "name"]));
    assert_eq!(rename["items"][0]["effect"], "document-edit");
    assert!(names(&search(json!({"query": "eye blink"})).unwrap()["items"])[..3].iter().all(|name| name.contains("blink")));
    assert_eq!(search(json!({"query": "NodeCommand_SetNodeName"})).unwrap()["items"][0]["name"], "node_rename");
    assert_eq!(search(json!({"query": "EditCommand_Undo"})).unwrap()["items"][0]["name"], "undo");

    // The start of a word counts, not letters inside one: "in" is in "string" and "art" in "start".
    let moved = search(json!({"query": "move layer in tree"})).unwrap();
    let ranked = names(&moved["items"]);
    let reparent = ranked.iter().position(|name| *name == "node_move");
    let transform = ranked.iter().position(|name| *name == "node_transform");
    assert!(reparent.is_some_and(|rank| rank < 5 && transform.is_none_or(|other| rank < other)), "{moved}");
    assert_eq!(search(json!({"query": "arameter"})).unwrap()["total"], 0);
    // The best match comes first even when a tool with more of the words has them only in its description.
    assert_eq!(search(json!({"query": "create a new parameter"})).unwrap()["items"][0]["name"], "parameter_create");
    let picture = search(json!({"query": "studio_picture"})).unwrap();
    assert_eq!((&picture["items"][0]["name"], &picture["items"][0]["required"]), (&json!("studio_picture"), &json!([])));

    let reads = search(json!({"query": "", "effect": "-", "limit": 50})).unwrap();
    let listed = names(&reads["items"]);
    assert_eq!(listed.len(), 50);
    assert!(listed.is_sorted() && reads["total"].as_u64().unwrap() > 50);
    assert!(reads["items"].as_array().unwrap().iter().all(|item| item["effect"] == "-"));
    assert_eq!(search(json!({"query": "zzzz"})).unwrap(), json!({"items": [], "total": 0}));
    assert_eq!(search(json!({"query": "render", "limit": 51})).unwrap_err(), "limit must be 1 to 50");
    assert!(search(json!({"effect": "edit"})).unwrap_err().starts_with("effect must be one of "));

    // Without a window the editor's tools are no answer; in the editor they are.
    let query = json!({"query": "editor_workspace_save"});
    assert!(!names(&search(query.clone()).unwrap()["items"]).contains(&"editor_workspace_save"));
    let editor = Caller { headless: false, ..Caller::default() };
    let found = session.with_caller(editor, |session| call(session, "tool_search", query)).unwrap();
    assert_eq!(found["items"][0]["name"], "editor_workspace_save");
}

#[test]
fn tool_describe_gives_definitions_and_names_what_is_missing() {
    let mut session = Session::new();
    let reply = call(&mut session, "tool_describe", json!({"names": ["node_rename", "no_tool", "EditCommand_Undo"]})).unwrap();
    assert_eq!(names(&reply["items"]), ["node_rename", "EditCommand_Undo"]);
    assert_eq!(reply["items"][0]["inputSchema"]["required"], json!(["id", "name"]));
    assert_eq!(reply["missing"], json!(["no_tool"]));
    for bad in [json!([]), json!([1]), json!(vec!["undo"; 21])] {
        assert_eq!(call(&mut session, "tool_describe", json!({"names": bad})).unwrap_err(), "names must be an array of 1 to 20 tool names");
    }
}

#[test]
fn tool_call_runs_the_inner_tool_and_the_guard_sees_it() {
    let mut session = session();
    let wrapped = |name: &str, arguments: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "tool_call", "arguments": {"name": name, "arguments": arguments}}});
    call(&mut session, "tool_call", json!({"name": "node_rename", "arguments": {"id": 4, "name": "Inner"}})).unwrap();
    assert_eq!(node(&session.snapshot()["model"], 4)["name"], "Inner");
    let refused = session.handle_mcp_guarded(&wrapped("node_rename", json!({"id": 4, "name": "No"})), |request| {
        assert_eq!(request["op"], "node.rename");
        Err("not allowed".into())
    }).unwrap();
    assert_eq!(refused["result"]["content"][0]["text"], "not allowed");
    let stale = json!({"name": "node_rename", "arguments": {"id": 4, "name": "x", "expectedRevision": 99}});
    assert!(call(&mut session, "tool_call", stale).unwrap_err().ends_with("revision conflict"));
    let nested = session.handle_mcp(&wrapped("tool_call", json!({"name": "undo"}))).unwrap();
    assert_eq!(nested["result"]["structuredContent"]["error"]["code"], "invalid_argument", "{nested}");
    assert!(call(&mut session, "tool_call", json!({"name": "editor_quit"})).unwrap_err().ends_with("this host has no window"));
    assert_eq!(node(&session.snapshot()["model"], 4)["name"], "Inner");
}

#[test]
fn a_modern_client_is_not_shown_old_names_or_a_missing_window() {
    let listed = |caller: &Caller| -> Vec<String> {
        mcp_discovery::list(caller).iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
    };
    let has = |names: &[String], name: &str| names.iter().any(|known| known == name);
    let old = listed(&Caller::mcp(None, ""));
    let modern = Caller::mcp(Some("2025-11-25"), "");
    let headless = listed(&modern);
    let editor = listed(&Caller { headless: false, ..modern.clone() });
    for name in ["NodeCommand_SetNodeName", "ViewCommand_CaptureLiveScreenshot", "editor_quit"] {
        assert!(has(&old, name) && !has(&headless, name), "{name}");
    }
    assert!(has(&editor, "editor_quit") && !has(&editor, "NodeCommand_SetNodeName"));
    for name in ["node_rename", "tool_search", "tool_describe", "tool_call", "edit_batch", "values_set", "parameters_list"] {
        assert!(has(&old, name) && has(&headless, name), "{name}");
    }

    let mut session = session();
    session.with_caller(modern.clone(), |session| {
        call(session, "NodeCommand_SetNodeName", json!({"id": 4, "name": "Still"})).unwrap();
        assert!(call(session, "editor_quit", json!({})).unwrap_err().ends_with("this host has no window"));
    });
    assert_eq!(node(&session.snapshot()["model"], 4)["name"], "Still");

    let core = mcp_discovery::list(&Caller { tools: ToolProfile::Core, headless: false, ..modern });
    let own: Vec<&Value> = core.iter().filter(|tool| !tool["name"].as_str().unwrap().starts_with("studio_")).collect();
    assert!(own.len() >= 38, "{} tools", own.len());
    assert!(["portrait_generate", "animations_list"].iter().all(|name| own.iter().any(|tool| tool["name"] == *name)));
    let bytes = serde_json::to_string(&own).unwrap().len();
    assert!(bytes < 60_000, "the core profile without the Studio tools takes {bytes} bytes");
}
