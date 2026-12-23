//! The gaps an agent met in the document tools: one test for each fix, through the MCP tool where there is one.

mod common;

use serde_json::{json, Value};
use soul2d_core::caller::Caller;
use soul2d_core::{depth_draw, scene_pick, Session};
use std::collections::BTreeSet;
use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

fn ok(session: &mut Session, op: &str, mut request: Value) -> Value {
    request["op"] = json!(op);
    let response = session.handle_request(&request);
    assert_eq!(response["succeeded"], true, "{op}: {response}");
    response["result"].clone()
}

fn refused(session: &mut Session, op: &str, mut request: Value) -> String {
    request["op"] = json!(op);
    let before = session.snapshot();
    let response = session.handle_request(&request);
    assert_eq!(response["succeeded"], false, "{op}: {response}");
    assert_eq!(session.snapshot(), before, "{op} changed something");
    response["message"].as_str().unwrap().to_owned()
}

/// A tool call as a current MCP client makes it.
fn tool(session: &mut Session, name: &str, arguments: Value) -> Value {
    let call = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
    let caller = Caller::mcp(Some("2025-06-18"), "test");
    session.with_caller(caller, |session| session.handle_mcp(&call)).unwrap()["result"].clone()
}

fn schema(name: &str) -> Value {
    let list = Session::new().handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    tools.iter().find(|tool| tool["name"] == name).unwrap_or_else(|| panic!("{name}"))["inputSchema"]["properties"].clone()
}

fn model(children: Value, param: Value) -> Value {
    json!({
        "nodes": {"uuid": 1, "name": "Root", "type": "Node", "enabled": true, "zsort": 0.0, "lockToRoot": false,
            "pinToMesh": false, "transform": transform(0.0, 0.0, 0.0, [1.0, 1.0]), "children": children},
        "param": param, "automation": [], "animations": {},
    })
}

fn session_with(children: Value) -> Session {
    session_from(children, json!([]))
}

fn session_from(children: Value, param: Value) -> Session {
    let mut session = Session::new();
    ok(&mut session, "new", json!({"model": model(children, param)}));
    session
}

fn transform(x: f64, y: f64, rotation: f64, scale: [f64; 2]) -> Value {
    json!({"trans": [x, y, 0.0], "rot": [0.0, 0.0, rotation], "scale": scale})
}

/// A square of 10 by 10 with its corner at the node's origin, drawn at `x`, `y`.
fn square(id: u32, x: f64, y: f64, zsort: f64) -> Value {
    json!({"uuid": id, "name": format!("Square {id}"), "type": "Part", "enabled": true, "zsort": zsort,
        "transform": transform(x, y, 0.0, [1.0, 1.0]), "children": [], "lockToRoot": false, "pinToMesh": false,
        "mesh": {"verts": [0.0, 0.0, 10.0, 0.0, 10.0, 10.0, 0.0, 10.0], "uvs": [0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0],
            "indices": [0, 1, 2, 0, 2, 3], "origin": [0.0, 0.0]},
        "textures": [4294967295u32], "blend_mode": "Normal", "tint": [1, 1, 1], "screenTint": [0, 0, 0],
        "emissionStrength": 1, "opacity": 1})
}

/// A one-axis parameter 7 with keys at 0 and 1 and the given bindings.
fn parameter(bindings: Value) -> Value {
    json!([{"uuid": 7, "name": "Move", "is_vec2": false, "min": [0.0, 0.0], "max": [1.0, 1.0], "defaults": [0.0, 0.0],
        "axis_points": [[0.0, 1.0], [0.0]], "merge_mode": "Additive", "bindings": bindings}])
}

/// Node 9, turned a quarter and doubled at (100, 50), around `child`.
fn turned(child: Value) -> Value {
    json!([{"uuid": 9, "name": "Arm", "type": "Node", "enabled": true, "zsort": 0.0, "lockToRoot": false,
        "pinToMesh": false, "transform": transform(100.0, 50.0, FRAC_PI_2, [2.0, 2.0]), "children": [child]}])
}

/// MeshGroup 6: two triangles over a 10 by 10 square.
fn group() -> Value {
    json!({"uuid": 6, "name": "Group", "type": "MeshGroup", "enabled": true, "zsort": 0.0,
        "transform": transform(0.0, 0.0, 0.0, [1.0, 1.0]), "children": [],
        "mesh": {"verts": [0.0, 0.0, 10.0, 0.0, 10.0, 10.0, 0.0, 10.0], "indices": [0, 1, 2, 0, 2, 3], "origin": [0.0, 0.0]}})
}

fn path(points: Value, curve: &str) -> Value {
    json!({"uuid": 8, "name": "Path", "type": "PathDeformer", "enabled": true, "zsort": 0.0,
        "transform": transform(0.0, 0.0, 0.0, [1.0, 1.0]), "children": [], "vertices": points, "curve_type": curve})
}

/// The drawn vertices of a Part.
fn drawn(session: &mut Session, id: u32) -> Vec<[f64; 2]> {
    let geometry = ok(session, "scene.geometry", json!({}));
    let part = geometry["parts"].as_array().unwrap().iter().find(|part| part["id"] == id).unwrap();
    serde_json::from_value(part["vertices"].clone()).unwrap()
}

fn numbers(value: &Value) -> Vec<f64> {
    serde_json::from_value(value.clone()).unwrap_or_else(|_| panic!("{value}"))
}

#[track_caller]
fn assert_near(found: &[f64], expected: &[f64]) {
    assert_eq!(found.len(), expected.len(), "{found:?} is not {expected:?}");
    assert!(found.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3), "{found:?} is not {expected:?}");
}

fn directory() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let path = std::env::temp_dir()
        .join(format!("soul2d-gaps-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&path).unwrap();
    common::scratch(path)
}

fn node(session: &mut Session, id: u32) -> Value {
    ok(session, "node.get", json!({"id": id}))
}

/// Grid 5 (2 by 2 over [-10, 10]) with the depths 0.1, 0.2, 0.3 and 0.4.
fn depth_grid() -> Session {
    session_with(json!([{
        "uuid": 5, "name": "Grid", "type": "GridDeformer", "grid_axis_x": [-10.0, 10.0], "grid_axis_y": [-10.0, 10.0],
        "depths": [0.1, 0.2, 0.3, 0.4],
    }]))
}

fn assert_depths(session: &mut Session, expected: &[f64]) {
    let depths = ok(session, "depth.list", json!({"target": 5}))["depths"].clone();
    let depths: Vec<f64> = depths.as_array().unwrap().iter().map(|depth| depth.as_f64().unwrap()).collect();
    assert_eq!(depths.len(), expected.len());
    assert!(depths.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-6), "{depths:?} is not {expected:?}");
}

#[test]
fn removing_the_last_depth_operation_gives_the_original_depths_back() {
    let original = [0.1, 0.2, 0.3, 0.4];
    let lift = json!({"type": "attached-point", "index": 0, "amount": 0.5});
    for remove in ["depth.ops.remove", "depth.ops.clear", "depth.ops.set", "depth.edit.apply"] {
        let mut session = depth_grid();
        ok(&mut session, "depth.ops.add", json!({"target": 5, "index": -1, "operation": lift}));
        ok(&mut session, "depth.ops.apply", json!({"target": 5}));
        assert_depths(&mut session, &[0.6, 0.2, 0.3, 0.4]);
        ok(&mut session, remove, json!({"target": 5, "index": 0, "operations": []}));
        assert_depths(&mut session, &original);
        assert!(node(&mut session, 5).get("depth-op-base-depths").is_none(), "{remove}");
        ok(&mut session, "depth.ops.apply", json!({"target": 5}));
        assert_depths(&mut session, &original);
    }
}

#[test]
fn a_misspelled_field_of_a_depth_operation_is_refused_with_its_place() {
    let mut session = depth_grid();
    let ring = json!({"type": "ring", "p0": [-5, 0], "p1": [5, 0], "amount": 0.2, "p0Angle": 180});
    let bad = json!({"type": "attached-point", "index": 0, "amount": 0.5, "amuont": 1});
    let before = session.snapshot();
    for (name, arguments) in [
        ("depth_ops_set", json!({"target": 5, "operations": [ring, bad]})),
        ("DepthMapCommand_SetDepthOps", json!({"target": 5, "operations": [ring, bad]})),
        ("depth_edit_apply", json!({"target": 5, "operations": [ring, bad]})),
    ] {
        let reply = tool(&mut session, name, arguments);
        let text = reply["content"][0]["text"].as_str().unwrap();
        assert!(reply["isError"] == true && text.contains("operations[1]") && text.contains("amuont"), "{name}: {reply}");
    }
    let reply = tool(&mut session, "depth_ops_add", json!({"target": 5, "index": -1, "operation": bad}));
    assert!(reply["isError"] == true && reply["content"][0]["text"].as_str().unwrap().contains("amuont"), "{reply}");
    let reply = tool(&mut session, "depth_ops_set", json!({"target": 5, "operations": [ring, {"type": "ring", "p0": [0, 0]}]}));
    let text = reply["content"][0]["text"].as_str().unwrap();
    assert!(reply["isError"] == true && text.contains("operations[1] needs p1, amount"), "{reply}");
    let long = tool(&mut session, "depth_ops_add", json!({"target": 5, "index": -1,
        "operation": {"type": "plane", "center": [0, 0], ("x".repeat(500)): 1}}));
    assert!(long["isError"] == true && long.to_string().len() < 1000, "{long}");
    assert_eq!(session.snapshot(), before);

    let plane = json!({"type": "plane", "center": [0, 0], "radiusX": 4, "radiusY": 3, "angle": 10, "targetDepth": 0.2,
        "flattenStrength": 0.5});
    let good = json!({"type": "attached-point", "index": 0, "amount": 0.5});
    let reply = tool(&mut session, "depth_ops_set", json!({"target": 5, "operations": [ring, good, plane]}));
    assert_ne!(reply["isError"], true, "{reply}");
    // What the list answers can be sent back.
    let listed = ok(&mut session, "depth.ops.list", json!({"target": 5}))["operations"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 3);
    let reply = tool(&mut session, "depth_ops_set", json!({"target": 5, "operations": listed}));
    assert_ne!(reply["isError"], true, "{reply}");

    // So can one that another program saved with fields of its own and without some of ours.
    let mut other = session_with(json!([{"uuid": 5, "name": "Grid", "type": "GridDeformer", "grid_axis_x": [-10.0, 10.0],
        "grid_axis_y": [-10.0, 10.0], "depth-ops": [{"type": "attached-point", "index": 1, "note": "mine"}]}]));
    let listed = ok(&mut other, "depth.ops.list", json!({"target": 5}))["operations"].clone();
    let reply = tool(&mut other, "depth_ops_set", json!({"target": 5, "operations": listed}));
    assert_ne!(reply["isError"], true, "{reply}");

    let variants = schema("depth_ops_set")["operations"]["items"]["oneOf"].clone();
    let required = |at: usize| variants[at]["required"].clone();
    assert_eq!(required(0), json!(["type", "index", "amount"]));
    assert_eq!(required(1), json!(["type", "p0", "p1", "amount"]));
    assert_eq!(required(2), json!(["type", "center"]));
    let width = &variants[1]["properties"]["width"];
    assert_eq!((&width["minimum"], &width["default"]), (&json!(0.5), &json!(1.0)));
    // An operation with only the required fields is read with the defaults of the schema.
    for (at, minimal) in [json!({"type": "attached-point", "index": 0, "amount": 0.1}),
        json!({"type": "ring", "p0": [0, 0], "p1": [1, 0], "amount": 0.1}), json!({"type": "plane", "center": [0, 0]})]
        .into_iter().enumerate() {
        let mut full = minimal.clone();
        for (key, property) in variants[at]["properties"].as_object().unwrap() {
            if key != "amount" && property.get("default").is_some() {
                full[key] = property["default"].clone();
            }
        }
        let depths = |operation: Value| {
            let mut session = depth_grid();
            ok(&mut session, "depth.edit.apply", json!({"target": 5, "operations": [operation]}));
            ok(&mut session, "depth.list", json!({"target": 5}))["depths"].clone()
        };
        assert_eq!(depths(minimal), depths(full));
    }
}

#[test]
fn the_depth_image_options_are_listed_as_the_parsers_read_them() {
    let names = |tool: &str, key: &str| -> Vec<String> {
        serde_json::from_value(schema(tool)[key]["enum"].clone()).unwrap_or_else(|_| panic!("{tool} {key}"))
    };
    for tool in ["depth_draw_layer_update", "depth_import_psd", "depth_import_psd_plan", "DepthMapCommand_ImportPSDDepths"] {
        let channels = names(tool, "channel");
        assert_eq!(channels.len(), depth_draw::Channel::ALL.len());
        assert!(channels.iter().all(|name| depth_draw::Channel::from_name(name).is_ok()));
        let convolutions = names(tool, "convolution");
        assert_eq!(convolutions.len(), depth_draw::Convolution::all().count());
        assert!(convolutions.iter().all(|name| depth_draw::Convolution::from_name(name).is_ok()));
    }
    let policies = names("depth_draw_binding_update", "mergePolicy");
    assert_eq!(policies.len(), 5);
    assert!(policies.iter().all(|name| depth_draw::MergePolicy::from_name(name).is_ok()));

    let mut session = depth_grid();
    let mut plan = |key: &str, value: &str| {
        let mut request = json!({"path": "/nonexistent/depth.psd"});
        request[key] = json!(value);
        refused(&mut session, "depth.import_psd.plan", request)
    };
    for key in ["missingPolicy", "channel", "convolution"] {
        assert!(plan(key, "Nope").contains("Nope"), "{key}");
        for name in names("depth_import_psd_plan", key) {
            assert!(!plan(key, &name).contains(&name), "{key} {name}");
        }
    }
}

#[test]
fn a_dry_run_of_a_depth_edit_reports_the_result_and_changes_nothing() {
    let mut session = depth_grid();
    let lift = json!({"target": 5, "dryRun": true, "operations": [{"type": "attached-point", "index": 0, "amount": 0.5}]});
    let before = session.snapshot();
    let reply = ok(&mut session, "depth.edit.apply", lift.clone());
    assert_near(&[reply["min"].as_f64().unwrap(), reply["max"].as_f64().unwrap()], &[0.2, 0.6]);
    assert_eq!(reply["changed"], 1);
    let direct = json!({"target": 5, "dryRun": true, "directEdits": true, "operations": [], "depths": [0.0, 0.0, 0.3, 0.4]});
    assert_eq!(ok(&mut session, "depth.edit.apply", direct)["changed"], 2);
    assert_eq!(session.snapshot(), before);
    let mut write = lift;
    write["dryRun"] = json!(false);
    ok(&mut session, "depth.edit.apply", write);
    assert_depths(&mut session, &[0.6, 0.2, 0.3, 0.4]);
}

#[test]
fn depth_render_draws_the_colour_ramp_over_the_grid() {
    let depths = [0.0f32, 0.1, 0.2, 0.3, 1.0, 0.5];
    let mut session = session_with(json!([{"uuid": 5, "name": "Grid", "type": "GridDeformer",
        "grid_axis_x": [-10.0, -5.0, 10.0], "grid_axis_y": [0.0, 10.0], "depths": depths}]));
    let file = directory().join("depth.png");
    let before = session.snapshot();
    let reply = tool(&mut session, "depth_render", json!({"target": 5, "width": 41, "height": 41, "path": file}));
    assert_eq!(session.snapshot(), before);
    assert_eq!(reply["content"][0]["mimeType"], "image/png", "{reply}");
    let picture = image::open(&file).unwrap().to_rgba8();
    assert_eq!(picture.dimensions(), (41, 41));
    let ramp = |depth: f32| depth_draw::depth_ramp_color(depth, 0.0, 1.0);
    // 20 units across 40 pixels: rows 10 to 30 hold the grid.
    for (index, [x, y]) in [[0, 10], [10, 10], [40, 10], [0, 30], [10, 30], [40, 30]].into_iter().enumerate() {
        assert_eq!(picture.get_pixel(x, y).0, ramp(depths[index]), "vertex {index}");
    }
    // Half way along an edge the colours of its ends are mixed.
    let (from, to) = (ramp(0.0), ramp(0.1));
    let middle = picture.get_pixel(5, 10).0;
    assert!((0..3).all(|i| (f64::from(middle[i]) - (f64::from(from[i]) + f64::from(to[i])) / 2.0).abs() <= 1.0), "{middle:?}");
    assert_eq!(picture.get_pixel(20, 9).0[3], 0);
    assert_eq!(picture.get_pixel(20, 31).0[3], 0);
    assert!(refused(&mut session, "depth.render", json!({"target": 1, "width": 9, "height": 9})).contains("GridDeformer"));
    let open = file.with_file_name("open.inx");
    ok(&mut session, "save", json!({"path": open}));
    let message = refused(&mut session, "depth.render", json!({"target": 5, "width": 9, "height": 9, "path": open}));
    assert!(message.contains("open document"), "{message}");
}

#[test]
fn a_misspelled_bone_constraint_is_refused_by_name() {
    let mut session = session_with(json!([{"uuid": 20, "name": "Rig", "type": "DepthRigRoot", "children": [{
        "uuid": 21, "name": "Bone", "type": "DepthBone", "boneId": "Bone", "restHead": [0.0, 0.0, 0.0],
        "restTail": [0.0, 10.0, 0.0], "children": []}]}]));
    let message = refused(&mut session, "rig.set_constraint", json!({"bone": 21, "constraint": {"lockRotaton": true}}));
    assert!(message.contains("lockRotaton"), "{message}");
    // Every declared field is stored.
    let declared = schema("rig_set_constraint")["constraint"].clone();
    assert_eq!(declared["additionalProperties"], false);
    for (key, property) in declared["properties"].as_object().unwrap() {
        let value = match property["type"].as_str().unwrap() {
            "boolean" => json!(true),
            "string" => json!("hinge"),
            "number" => json!(0.5),
            _ if key == "hingeAxis" => json!([0.0, 1.0, 0.0]),
            _ => json!([-1.0, 1.0]),
        };
        let mut constraint = json!({});
        constraint[key] = value.clone();
        ok(&mut session, "rig.set_constraint", json!({"bone": 21, "constraint": constraint}));
        assert_eq!(node(&mut session, 21)[key], value, "{key}");
    }
}

#[test]
fn the_property_lists_are_the_ones_the_operations_know() {
    let listed: Vec<String> = serde_json::from_value(schema("node_property_set")["property"]["enum"].clone()).unwrap();
    let types = ["Node", "Part", "Composite", "DynamicComposite", "Mask", "Camera", "MeshGroup", "PathDeformer", "GridDeformer",
        "SimplePhysics", "DepthRigRoot", "DepthBone"];
    let known: BTreeSet<String> =
        types.iter().flat_map(|kind| soul2d_core::properties_for(kind)).map(|property| property.name.to_owned()).collect();
    assert_eq!(listed.len(), known.len());
    assert_eq!(listed.into_iter().collect::<BTreeSet<_>>(), known);

    let listed: Vec<String> = serde_json::from_value(schema("deformer_set")["property"]["enum"].clone()).unwrap();
    assert_eq!(listed.len(), 11);
    for property in listed {
        let mut session = session_with(json!([group(), path(json!([0.0, 0.0, 5.0, 5.0]), "Spline"), {
            "uuid": 5, "name": "Grid", "type": "GridDeformer", "grid_axis_x": [-1.0, 1.0], "grid_axis_y": [-1.0, 1.0]}]));
        ok(&mut session, "deformer.set", json!({"nodes": [8], "property": "PathDeformPhysicsEnabled", "value": true}));
        let id = match property.as_str() {
            name if name.starts_with("Grid") => 5,
            name if name.starts_with("MeshGroup") => 6,
            _ => 8,
        };
        let value = match property.as_str() {
            "PathDeformCurveType" => json!("Bezier"),
            name if ["Dynamic", "Children", "Enabled"].iter().any(|end| name.ends_with(end)) => json!(true),
            _ => json!(0.5),
        };
        ok(&mut session, "deformer.set", json!({"nodes": [id], "property": property, "value": value}));
    }
}

#[test]
fn node_transform_moves_to_a_world_position_and_by_a_difference() {
    // The parent is keyed too: at the current value it is 30 further right.
    let keyed = parameter(json!([{"node": 9, "param_name": "transform.t.x", "interpolate_mode": "Linear",
        "values": [[0.0], [30.0]], "isSet": [[true], [true]]}]));
    let mut session = session_from(turned(square(4, 3.0, 4.0, 0.0)), keyed);
    ok(&mut session, "value.set", json!({"id": 7, "value": [1.0, 0.0]}));
    let origin = |session: &mut Session| drawn(session, 4)[0];
    tool(&mut session, "node_transform", json!({"id": 4, "space": "world", "translation": [12.5, -40.0, 0.0]}));
    assert_near(&origin(&mut session), &[12.5, -40.0]);
    ok(&mut session, "node.transform", json!({"id": 4, "space": "world", "relative": true, "translation": [1.0, 2.0, 0.0]}));
    assert_near(&origin(&mut session), &[13.5, -38.0]);
    ok(&mut session, "node.transform", json!({"id": 4, "space": "world", "component": "translationY", "value": 7.0}));
    assert_near(&origin(&mut session), &[13.5, 7.0]);
    let at = numbers(&node(&mut session, 4)["transform"]["trans"]);
    ok(&mut session, "undo", json!({}));
    assert_near(&origin(&mut session), &[13.5, -38.0]);
    ok(&mut session, "redo", json!({}));

    ok(&mut session, "node.transform", json!({"id": 4, "relative": true, "translation": [1.0, 2.0, 3.0],
        "rotation": [0.0, 0.0, 0.5], "scale": [2.0, 3.0], "zsort": 1.5}));
    ok(&mut session, "node.transform", json!({"id": 4, "relative": true, "component": "scaleX", "value": 2.0}));
    let stored = node(&mut session, 4);
    assert_near(&numbers(&stored["transform"]["trans"]), &[at[0] + 1.0, at[1] + 2.0, at[2] + 3.0]);
    assert_near(&numbers(&stored["transform"]["rot"]), &[0.0, 0.0, 0.5]);
    assert_near(&numbers(&stored["transform"]["scale"]), &[4.0, 3.0]);
    assert_eq!(stored["zsort"], 1.5);

    refused(&mut session, "node.transform", json!({"id": 4, "space": "world", "rotation": [0.0, 0.0, 1.0]}));
    refused(&mut session, "node.transform", json!({"id": 4, "space": "canvas", "translation": [0.0, 0.0, 0.0]}));
    ok(&mut session, "node.transform", json!({"id": 9, "scale": [0.0, 1.0]}));
    let message = refused(&mut session, "node.transform", json!({"id": 4, "space": "world", "translation": [0.0, 0.0, 0.0]}));
    assert!(message.contains("parent"), "{message}");
    // A node locked to the root does not follow the parent, so a flattened one is no obstacle.
    let mut locked = square(4, 3.0, 4.0, 0.0);
    locked["lockToRoot"] = json!(true);
    let mut session = session_with(turned(locked));
    ok(&mut session, "node.transform", json!({"id": 9, "scale": [0.0, 1.0]}));
    ok(&mut session, "node.transform", json!({"id": 4, "space": "world", "translation": [12.5, -40.0, 0.0]}));
    assert_near(&origin(&mut session), &[12.5, -40.0]);
    // A deformed group carries a node below it by an amount that depends on where the node is.
    let mut bent = group();
    bent["children"] = json!([{"uuid": 9, "name": "Arm", "type": "Node", "enabled": true, "zsort": 0.0, "lockToRoot": false,
        "pinToMesh": false, "transform": transform(1.0, 1.0, 0.0, [1.0, 1.0]), "children": []}]);
    bent["translate_children"] = json!(true);
    let stretch = parameter(json!([{"node": 6, "param_name": "deform", "interpolate_mode": "Linear", "isSet": [[true], [true]],
        "values": [[[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]]], [[[0.0, 0.0], [5.0, 1.0], [12.0, 9.0], [-2.0, 5.0]]]]}]));
    let mut session = session_from(json!([bent]), stretch);
    ok(&mut session, "value.set", json!({"id": 7, "value": [1.0, 0.0]}));
    for target in [[6.0, 9.0], [11.0, 3.0], [1.0, 13.0], [40.0, -20.0], [6.0, 9.0]] {
        ok(&mut session, "node.transform", json!({"id": 9, "space": "world", "translation": [target[0], target[1], 0.0]}));
        let world = ok(&mut session, "scene.evaluate", json!({}))["worldMatrices"]["9"].clone();
        assert_near(&[world[0][3].as_f64().unwrap(), world[1][3].as_f64().unwrap()], &target);
    }
}

#[test]
fn a_mesh_group_takes_mesh_edits_and_mirroring() {
    let mut session = session_with(json!([group()]));
    let before = node(&mut session, 6);
    let reply = ok(&mut session, "mesh.edit", json!({"id": 6, "edits": [{"op": "move", "indices": [2], "delta": [2.0, 3.0]}]}));
    assert_eq!((&reply["vertices"], &reply["triangles"]), (&json!(4), &json!(2)));
    let moved = node(&mut session, 6);
    assert_near(&numbers(&moved["mesh"]["verts"]), &[0.0, 0.0, 10.0, 0.0, 12.0, 13.0, 0.0, 10.0]);
    ok(&mut session, "undo", json!({}));
    assert_eq!(node(&mut session, 6), before);
    let reply = ok(&mut session, "mesh.edit", json!({"id": 6, "edits": [{"op": "add", "pos": [20.0, 5.0]},
        {"op": "connect", "a": 4, "b": 1}, {"op": "connect", "a": 4, "b": 2}]}));
    assert_eq!((&reply["vertices"], &reply["triangles"]), (&json!(5), &json!(3)));
    ok(&mut session, "undo", json!({}));

    ok(&mut session, "mesh.mirror", json!({"node": 6, "axis": "x", "origin": [5.0, 0.0], "vertices": [2]}));
    assert_near(&numbers(&node(&mut session, 6)["mesh"]["verts"]), &[0.0, 0.0, 10.0, 0.0, 0.0, 10.0, 0.0, 10.0]);
    ok(&mut session, "undo", json!({}));
    assert_eq!(node(&mut session, 6), before);

    // What else the mesh stores keeps up: the lines of a grid, and texture coordinates for a new vertex.
    let mut grid = group();
    grid["mesh"]["grid_axes"] = json!([[0.0, 10.0], [0.0, 10.0]]);
    grid["mesh"]["uvs"] = grid["mesh"]["verts"].clone();
    let after = |op: &str, request: Value| {
        let mut session = session_with(json!([grid]));
        ok(&mut session, op, request);
        node(&mut session, 6)["mesh"].clone()
    };
    let edit = |edit: Value| after("mesh.edit", json!({"id": 6, "edits": [edit]}));
    let moved = edit(json!({"op": "move", "indices": [1, 2], "delta": [2.0, 0.0]}));
    assert_eq!(moved["grid_axes"], json!([[0.0, 10.0], [0.0, 12.0]]));
    assert_eq!(edit(json!({"op": "move", "indices": [2], "delta": [2.0, 3.0]})).get("grid_axes"), None);
    let wider = edit(json!({"op": "grid_axes", "ys": [0.0, 10.0], "xs": [0.0, 5.0, 10.0]}));
    assert_eq!((wider["verts"].as_array().unwrap().len(), wider["uvs"].as_array().unwrap().len()), (12, 12));
    let mirrored = after("mesh.mirror", json!({"node": 6, "axis": "x", "origin": [5.0, 0.0], "vertices": [2]}));
    assert_eq!(mirrored.get("grid_axes"), None);
}

#[test]
fn deformer_define_mesh_refuses_bad_indices_and_coordinates() {
    let mut session = session_with(json!([group()]));
    let mesh = json!({"nodes": [6], "vertices": [0.0, 0.0, 4.0, 0.0, 0.0, 4.0], "indices": [0, 1, 2]});
    for (key, value) in [("indices", json!([0, 1, -1])), ("indices", json!([0, 1, 3])), ("uvs", json!([0.0, 0.0]))] {
        let mut bad = mesh.clone();
        bad[key] = value;
        refused(&mut session, "deformer.define_mesh", bad);
    }
    for name in ["deformer_define_mesh", "VertexCommand_DefineMesh"] {
        assert_eq!(schema(name)["indices"]["items"]["minimum"], 0, "{name}");
    }
    let mut full = mesh;
    full["uvs"] = json!([0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    full["origin"] = json!([1.0, 1.0]);
    let reply = tool(&mut session, "deformer_define_mesh", full);
    assert_ne!(reply["isError"], true, "{reply}");
    let stored = node(&mut session, 6)["mesh"].clone();
    assert_near(&numbers(&stored["origin"]), &[1.0, 1.0]);
    assert_eq!(stored["uvs"].as_array().unwrap().len(), 6);
}

#[test]
fn mesh_select_reads_the_rest_points_of_every_deformer() {
    let mut session = session_with(json!([group(), path(json!([0.0, 0.0, 5.0, 5.0, 9.0, 1.0]), "Spline"), {
        "uuid": 5, "name": "Grid", "type": "GridDeformer", "grid_axis_x": [0.0, 4.0, 8.0], "grid_axis_y": [0.0, 6.0]}]));
    for (id, count) in [(6, 4), (8, 3), (5, 6)] {
        let all = ok(&mut session, "mesh.select", json!({"id": id, "rect": [-1.0, -1.0, 11.0, 11.0]}));
        assert_eq!(all["selected"].as_array().unwrap().len(), count, "{id}");
    }
    let one = ok(&mut session, "mesh.select", json!({"id": 5, "rect": [3.0, 5.0, 5.0, 7.0]}));
    assert_eq!(one["selected"], json!([4]));
}

#[test]
fn canvas_coordinates_go_there_and_back() {
    let mut part = square(4, 3.0, 4.0, 0.0);
    part["mesh"]["origin"] = json!([5.0, 5.0]);
    let keys = json!([{"node": 4, "param_name": "deform", "interpolate_mode": "Linear", "isSet": [[true], [true]],
        "values": [[[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]]], [[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]]]]}]);
    let mut session = session_from(turned(part.clone()), parameter(keys));
    let before = drawn(&mut session, 4);
    let around = |p: [f64; 2]| json!([p[0] - 1.0, p[1] - 1.0, p[0] + 1.0, p[1] + 1.0]);
    for (index, p) in before.iter().enumerate() {
        let hit = ok(&mut session, "mesh.select", json!({"id": 4, "space": "canvas", "rect": around(*p)}));
        assert_eq!(hit["selected"], json!([index]));
    }
    // A key moves the vertex as drawn.
    ok(&mut session, "deform.edit", json!({"id": 4, "parameter": 7, "key": [0, 0], "tool": "translate", "space": "canvas",
        "rect": around(before[1]), "delta": [6.0, -4.0]}));
    let after = drawn(&mut session, 4);
    assert_near(&after[1], &[before[1][0] + 6.0, before[1][1] - 4.0]);
    assert_near(&after[2], &before[2]);
    ok(&mut session, "undo", json!({}));
    // The other tools map their points: inflating about a drawn vertex leaves it in place and moves the others from it.
    let inflate = |space: &str, center: [f64; 2]| json!({"id": 4, "parameter": 7, "key": [0, 0], "tool": "inflate", "space": space,
        "brush": {"kind": "circle", "radius": 100.0}, "samples": [{"center": center, "amount": 0.5}]});
    ok(&mut session, "deform.edit", inflate("canvas", before[0]));
    let mapped = drawn(&mut session, 4);
    assert_near(&mapped[0], &before[0]);
    ok(&mut session, "undo", json!({}));
    ok(&mut session, "deform.edit", inflate("local", [0.0, 0.0]));
    let local = drawn(&mut session, 4);
    assert_near(&mapped.concat(), &local.concat());
    assert!(local != before);

    let mut session = session_with(turned(part));
    ok(&mut session, "mesh.edit", json!({"id": 4, "space": "canvas", "edits": [
        {"op": "move", "indices": [2], "delta": [5.0, 7.0]}, {"op": "add", "pos": [77.0, 33.0]},
        {"op": "connect", "a": 4, "b": 0}, {"op": "connect", "a": 4, "b": 1}]}));
    let after = drawn(&mut session, 4);
    assert_near(&after[2], &[before[2][0] + 5.0, before[2][1] + 7.0]);
    assert_near(&after[4], &[77.0, 33.0]);
    // A canvas rectangle is no rectangle of a turned node.
    let grid = json!({"id": 4, "space": "canvas", "edits": [{"op": "grid_create", "bounds": [0.0, 0.0, 9.0, 9.0]}]});
    assert!(refused(&mut session, "mesh.edit", grid).contains("rotated"));
    refused(&mut session, "mesh.select", json!({"id": 4, "space": "world", "rect": [0.0, 0.0, 1.0, 1.0]}));

    // A MeshGroup and a path are not drawn: (x, y) is (100 - 2y, 50 + 2x) under node 9.
    for (id, node) in [(6, group()), (8, path(json!([0.0, 0.0, 10.0, 0.0, 10.0, 10.0]), "Spline"))] {
        let mut session = session_with(turned(node));
        let hit = ok(&mut session, "mesh.select", json!({"id": id, "space": "canvas", "rect": around([100.0, 70.0])}));
        assert_eq!(hit["selected"], json!([1]), "{id}");
        ok(&mut session, "mesh.edit", json!({"id": id, "space": "canvas", "edits": [
            {"op": "move", "indices": [1], "delta": [2.0, 4.0]}]}));
        let hit = ok(&mut session, "mesh.select", json!({"id": id, "rect": [11.99, -1.01, 12.01, -0.99]}));
        assert_eq!(hit["selected"], json!([1]), "{id}");
    }
}

#[test]
fn every_point_of_a_canvas_edit_is_mapped() {
    // A vertex (x, y) of the turned Part, or a move by (x, y), as it is on the canvas.
    let at = |x: f64, y: f64| json!([100.0 - 2.0 * (y + 4.0), 50.0 + 2.0 * (x + 3.0)]);
    let by = |x: f64, y: f64| json!([-2.0 * y, 2.0 * x]);
    let same = |x: f64, y: f64| json!([x, y]);
    type Place<'a> = &'a dyn Fn(f64, f64) -> Value;
    let brush = json!({"kind": "circle", "radius": 8.0});
    let deforms = |at: Place, by: Place| [
        json!({"tool": "brush", "brush": brush, "stroke": [at(0.0, 0.0), at(3.0, 1.0)]}),
        json!({"tool": "path_deform", "path": [at(-5.0, 0.0), at(15.0, 0.0)], "target": [at(-5.0, 0.0), at(15.0, 5.0)]}),
        json!({"tool": "warp", "grid": {"columns": 1, "rows": 1, "points": [at(0.0, 0.0), at(12.0, 0.0), at(0.0, 10.0), at(10.0, 10.0)]}}),
        json!({"tool": "perspective", "corners": [at(0.0, 0.0), at(12.0, 1.0), at(0.0, 10.0), at(10.0, 10.0)]}),
        json!({"tool": "bezier_translate", "index": 1, "delta": by(2.0, 3.0)}),
        json!({"tool": "bezier_rotate", "locked": 0, "index": 1, "from": at(10.0, 0.0), "to": at(8.0, 6.0)}),
        json!({"tool": "translate", "lasso": [at(-1.0, -1.0), at(11.0, -1.0), at(5.0, 6.0), at(-1.0, -1.0)], "delta": by(1.0, 2.0)}),
    ];
    let edits = |at: Place, by: Place| [
        json!([{"op": "move", "indices": [2], "delta": by(1.0, 2.0)}]),
        json!([{"op": "remove", "at": at(10.0, 0.0)}]),
        json!([{"op": "cut", "from": at(-5.0, 4.0), "to": at(15.0, 4.0)}]),
        json!([{"op": "grid_move", "vertex": 0, "to": at(-2.0, -3.0)}]),
        json!([{"op": "path_deform", "path": [at(-5.0, 0.0), at(15.0, 0.0)], "target": [at(-5.0, 0.0), at(15.0, 5.0)]}]),
    ];
    let zero = json!([[[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]]], [[[0.0, 0.0], [0.0, 0.0], [0.0, 0.0], [0.0, 0.0]]]]);
    let keys = parameter(json!([{"node": 4, "param_name": "deform", "interpolate_mode": "Linear",
        "isSet": [[true], [true]], "values": zero}]));
    let result = |op: &str, param: &Value, mut request: Value, space: &str| {
        request["id"] = json!(4);
        request["space"] = json!(space);
        let mut session = session_from(turned(square(4, 3.0, 4.0, 0.0)), param.clone());
        let before = drawn(&mut session, 4);
        ok(&mut session, op, request.clone());
        let after = drawn(&mut session, 4);
        assert_ne!(after, before, "{request}");
        after.concat()
    };
    for (local, canvas) in deforms(&same, &same).into_iter().zip(deforms(&at, &by)) {
        let [local, canvas] = [(local, "local"), (canvas, "canvas")].map(|(mut request, space)| {
            request["parameter"] = json!(7);
            request["key"] = json!([0, 0]);
            result("deform.edit", &keys, request, space)
        });
        assert_near(&canvas, &local);
    }
    for (local, canvas) in edits(&same, &same).into_iter().zip(edits(&at, &by)) {
        let [local, canvas] = [(local, "local"), (canvas, "canvas")]
            .map(|(edits, space)| result("mesh.edit", &json!([]), json!({"edits": edits}), space));
        assert_near(&canvas, &local);
    }
}

/// The curve of a PathDeformer as `scene_deform` draws it: Catmull-Rom through the points, or one Bezier curve.
fn curve(points: &[[f64; 2]], kind: &str) -> Vec<[f64; 2]> {
    let mix = |a: [f64; 2], b: [f64; 2], t: f64| [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
    (0..=1000).map(|i| {
        let t = f64::from(i) / 1000.0;
        if kind == "Bezier" {
            let mut level = points.to_vec();
            while level.len() > 1 {
                level = level.windows(2).map(|ends| mix(ends[0], ends[1], t)).collect();
            }
            return level[0];
        }
        let along = t * (points.len() - 1) as f64;
        let i = (along as usize).min(points.len() - 2);
        let (u, at) = (along - i as f64, |i: usize| points[i.min(points.len() - 1)]);
        let [p0, p1, p2, p3] = [at(i.saturating_sub(1)), at(i), at(i + 1), at(i + 2)];
        [0, 1].map(|k| 0.5 * (2.0 * p1[k] + (p2[k] - p0[k]) * u + (2.0 * p0[k] - 5.0 * p1[k] + 4.0 * p2[k] - p3[k]) * u * u
            + (3.0 * p1[k] - p0[k] - 3.0 * p2[k] + p3[k]) * u * u * u))
    }).collect()
}

/// Largest distance from a point of one curve to the other.
fn apart(a: &[[f64; 2]], b: &[[f64; 2]]) -> f64 {
    let one_way = |a: &[[f64; 2]], b: &[[f64; 2]]| a.iter()
        .map(|p| b.iter().map(|q| (p[0] - q[0]).hypot(p[1] - q[1])).fold(f64::INFINITY, f64::min))
        .fold(0.0, f64::max);
    one_way(a, b).max(one_way(b, a))
}

#[test]
fn a_control_point_is_inserted_on_the_curve_and_keeps_it() {
    let points = [[0.0, 0.0], [40.0, 30.0], [90.0, 35.0], [130.0, 5.0], [170.0, 0.0]];
    for (kind, tolerance) in [("Spline", 0.5), ("Bezier", 0.2)] {
        for at in [[62.0, 40.0], [15.0, 20.0], [115.0, 10.0], [150.0, -5.0]] {
            let mut session = session_with(json!([path(json!(points.concat()), kind)]));
            let before = node(&mut session, 8);
            let old = curve(&points, kind);
            let reply = ok(&mut session, "deformer.path_insert", json!({"id": 8, "point": at}));
            let stored = numbers(&node(&mut session, 8)["vertices"]);
            let new: Vec<[f64; 2]> = stored.chunks(2).map(|p| [p[0], p[1]]).collect();
            assert_eq!(new.len(), 6);
            assert_eq!((new[0], new[5]), (points[0], points[4]));
            let deviation = apart(&old, &curve(&new, kind));
            assert!(deviation < tolerance, "{kind} {at:?}: {deviation}, told {}", reply["deviation"]);
            assert!((deviation - reply["deviation"].as_f64().unwrap()).abs() < 0.2, "{kind} {at:?}: {deviation} {reply}");
            if kind == "Spline" {
                let nearest = old.iter().copied().min_by(|a, b| {
                    let away = |p: &[f64; 2]| (p[0] - at[0]).hypot(p[1] - at[1]);
                    away(a).total_cmp(&away(b))
                }).unwrap();
                let inserted = new[reply["index"].as_u64().unwrap() as usize];
                assert!((inserted[0] - nearest[0]).hypot(inserted[1] - nearest[1]) < 0.2, "{inserted:?} {nearest:?}");
            }
            ok(&mut session, "undo", json!({}));
            assert_eq!(node(&mut session, 8), before);
        }
    }
    let mut session = session_with(turned(path(json!([0.0, 0.0, 10.0, 0.0]), "Spline")));
    let reply = tool(&mut session, "deformer_path_insert", json!({"id": 8, "space": "canvas", "point": [103.0, 58.0]}));
    assert_ne!(reply["isError"], true, "{reply}");
    assert_near(&numbers(&node(&mut session, 8)["vertices"]), &[0.0, 0.0, 4.0, 0.0, 10.0, 0.0]);
    let message = refused(&mut session, "deformer.path_insert", json!({"id": 8, "point": [4.0, 1.0]}));
    assert!(message.contains("control point 1"), "{message}");
    for edit in [json!({"edits": [{"op": "add", "pos": [1.0, 1.0]}]}),
        json!({"edits": [{"op": "move", "indices": [1], "delta": [1.0, 1.0]}], "mirror": {"horizontal": true}})] {
        let mut request = edit;
        request["id"] = json!(8);
        refused(&mut session, "mesh.edit", request);
    }
}

#[test]
fn scene_pick_lists_what_a_click_selects_front_first() {
    let mut children = vec![square(3, 0.0, 0.0, 0.0), square(4, 5.0, 0.0, -1.0), square(5, 5.0, 5.0, -2.0)];
    children[1]["textures"] = json!([0]);
    children[1]["opacity"] = json!(0.5);
    // Left half opaque, right half clear.
    let mut texture = image::RgbaImage::new(4, 4);
    for (x, _, pixel) in texture.enumerate_pixels_mut() {
        *pixel = image::Rgba([9, 9, 9, if x < 2 { 255 } else { 0 }]);
    }
    let mut png = Vec::new();
    texture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let text = serde_json::to_vec(&model(json!(children), json!([]))).unwrap();
    let mut bytes = b"TRNSRTS\0".to_vec();
    bytes.extend((text.len() as u32).to_be_bytes());
    bytes.extend(text);
    bytes.extend(b"TEX_SECT\0\0\0\x01");
    bytes.extend((png.len() as u32).to_be_bytes());
    bytes.push(0);
    bytes.extend(png);
    let file = directory().join("pick.inx");
    std::fs::write(&file, bytes).unwrap();
    let mut session = Session::new();
    ok(&mut session, "open", json!({"path": file}));

    let pick = |session: &mut Session, request: Value| -> Vec<(u64, f64)> {
        let reply = ok(session, "scene.pick", request);
        reply["items"].as_array().unwrap().iter().map(|item| (item["uuid"].as_u64().unwrap(), item["alpha"].as_f64().unwrap())).collect()
    };
    for point in [[6.0, 6.0], [2.0, 2.0], [6.0, 2.0], [12.0, 12.0], [30.0, 0.0]] {
        let geometry = scene_pick::parse_geometry(&ok(&mut session, "scene.geometry", json!({}))).unwrap();
        let first = pick(&mut session, json!({"point": point})).first().map(|(id, _)| *id as u32);
        assert_eq!(first, scene_pick::hit_test(&geometry, point), "{point:?}");
    }
    assert_eq!(pick(&mut session, json!({"point": [6.0, 6.0]})), [(5, 1.0), (4, 0.5), (3, 1.0)]);
    assert_eq!(pick(&mut session, json!({"point": [9.9, 6.0], "alphaThreshold": 0.0})), [(5, 1.0), (4, 0.5), (3, 1.0)]);
    assert_eq!(pick(&mut session, json!({"point": [12.0, 2.0]})), [(4, 0.0)]);
    assert_eq!(pick(&mut session, json!({"point": [12.0, 2.0], "alphaThreshold": 0.1})), []);
    assert_eq!(pick(&mut session, json!({"point": [6.0, 6.0], "limit": 2})), [(5, 1.0), (4, 0.5)]);
    let item = ok(&mut session, "scene.pick", json!({"point": [12.0, 2.0]}))["items"][0].clone();
    assert_eq!((&item["name"], &item["type"], &item["zsort"]), (&json!("Square 4"), &json!("Part"), &json!(-1.0)));

    ok(&mut session, "node.lock.set", json!({"nodes": [5], "locked": true}));
    assert_eq!(pick(&mut session, json!({"point": [6.0, 6.0], "limit": 1})), [(4, 0.5)]);
    assert_eq!(pick(&mut session, json!({"point": [6.0, 6.0], "limit": 1, "respectLocks": false})), [(5, 1.0)]);
}

#[test]
fn bounds_of_nodes_is_the_extent_of_their_vertices() {
    let mut children = turned(square(4, 3.0, 4.0, 0.0));
    children.as_array_mut().unwrap().push(square(3, -200.0, 0.0, 0.0));
    let mut session = session_with(children);
    let extent = |vertices: &[[f64; 2]]| {
        let side = |k: usize| vertices.iter().map(move |v| v[k]);
        [side(0).fold(f64::INFINITY, f64::min), side(1).fold(f64::INFINITY, f64::min),
            side(0).fold(f64::NEG_INFINITY, f64::max), side(1).fold(f64::NEG_INFINITY, f64::max)]
    };
    let vertices = drawn(&mut session, 4);
    for id in [4, 9] {
        let reply = ok(&mut session, "bounds", json!({"nodes": [id]}));
        assert_near(&numbers(&reply["bounds"]), &extent(&vertices));
    }
    let both = [vertices, drawn(&mut session, 3)].concat();
    assert_near(&numbers(&ok(&mut session, "bounds", json!({"nodes": [4, 3]}))["bounds"]), &extent(&both));
    let keyed = parameter(json!([{"node": 4, "param_name": "transform.t.x", "interpolate_mode": "Linear",
        "values": [[0.0], [30.0]], "isSet": [[true], [true]]}]));
    let mut posed = session_from(json!([square(4, 0.0, 0.0, 0.0)]), keyed);
    let reply = ok(&mut posed, "bounds", json!({"nodes": [4], "values": {"7": [1.0, 0.0]}}));
    assert_near(&numbers(&reply["bounds"]), &[30.0, 0.0, 40.0, 10.0]);
    refused(&mut session, "bounds", json!({"nodes": [77]}));
    refused(&mut session, "bounds", json!({"nodes": []}));
}

/// The Motion3 file of one curve that has every kind of segment.
fn motion(restricted: bool) -> Value {
    json!({"Version": 3, "Meta": {"Duration": 4.0, "Fps": 30.0, "AreBeziersRestricted": restricted, "CurveCount": 2,
            "TotalSegmentCount": 5, "TotalPointCount": 9},
        "Curves": [{"Target": "Model", "Id": "Opacity", "Segments": [0, 1, 0, 1, 1]},
            {"Target": "Parameter", "Id": "ParamMouthOpenY",
                "Segments": [0, 0, 0, 1, 0.5, 1, 1.1, 0.6, 1.8, 0.9, 2, 1, 2, 3, 0.25, 3, 4, 0]}]})
}

fn import_motion(restricted: bool) -> Session {
    let file = directory().join("talk.motion3.json");
    std::fs::write(&file, motion(restricted).to_string()).unwrap();
    let mut session = session_with(json!([]));
    ok(&mut session, "motion3.import", json!({"name": "Talk", "path": file}));
    session
}

#[test]
fn motion3_points_read_gives_the_indices_that_motion3_point_set_takes() {
    let mut session = import_motion(false);
    let read = |session: &mut Session| {
        let reply = tool(session, "motion3_points_read", json!({"name": "Talk", "curve": 1}));
        assert_eq!(reply["isError"], false, "{reply}");
        reply["structuredContent"].clone()
    };
    let curve = read(&mut session);
    assert_eq!((&curve["name"], &curve["target"], &curve["id"]), (&json!("Talk"), &json!("Parameter"), &json!("ParamMouthOpenY")));
    assert_eq!(curve["revision"], session.snapshot()["revision"]);
    assert_eq!(curve["items"], json!([
        {"index": 0, "time": 0.0, "value": 0.0, "type": "linear"},
        {"index": 1, "time": 1.0, "value": 0.5, "type": "bezier", "out": {"index": 2, "time": 1.1, "value": 0.6}},
        {"index": 4, "time": 2.0, "value": 1.0, "type": "stepped", "in": {"index": 3, "time": 1.8, "value": 0.9}},
        {"index": 5, "time": 3.0, "value": 0.25, "type": "inverseStepped"},
        {"index": 6, "time": 4.0, "value": 0.0},
    ]));
    // Every index written back changes the point that was read under it.
    let places = [(0, "/items/0"), (1, "/items/1"), (2, "/items/1/out"), (3, "/items/2/in"), (4, "/items/2"), (5, "/items/3"),
        (6, "/items/4")];
    for (index, place) in places {
        let value = 10.0 + f64::from(index);
        ok(&mut session, "motion3.point.set", json!({"name": "Talk", "curve": 1, "point": index, "value": value}));
        assert_eq!(read(&mut session).pointer(place).unwrap()["value"], value, "{place}");
    }
    let message = refused(&mut session, "motion3.points.read", json!({"name": "Talk", "curve": 2}));
    assert_eq!(message, "motion curve index 2 is out of range");

    let mut session = import_motion(true);
    let curve = read(&mut session);
    let handles = [&curve["items"][1]["out"]["time"], &curve["items"][2]["in"]["time"]].map(|time| time.as_f64().unwrap());
    assert_near(&handles, &[4.0 / 3.0, 5.0 / 3.0]);
}

#[test]
fn flip_pairs_are_set_as_the_editor_stores_them_and_used() {
    let mut session = session_with(json!([square(2, 0.0, 0.0, 0.0), square(3, 0.0, 0.0, 0.0), square(4, 0.0, 0.0, 0.0)]));
    let read = |session: &mut Session| ok(session, "flip_pairs.read", json!({}))["pairs"].clone();
    assert_eq!(read(&mut session), json!([]));
    let reply = tool(&mut session, "flip_pairs_set", json!({"pairs": [[2, 3]]}));
    assert_eq!((&reply["isError"], &reply["structuredContent"]["changed"]), (&json!(false), &json!(true)), "{reply}");
    assert_eq!(read(&mut session), json!([[2, 3]]));
    let stored = ok(&mut session, "extdata.get", json!({"key": "com.inochi2d.creator.FlipConfig"}));
    let table = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, stored["base64"].as_str().unwrap()).unwrap();
    assert_eq!(table, br#"[{"uuid1":2,"uuid2":3}]"#);

    // The keys of node 2 go to node 3 in the copy.
    let id = ok(&mut session, "parameter.create", json!({"dimensions": 1, "name": "Wink"}))["uuid"].clone();
    ok(&mut session, "binding.set_trs", json!({"parameter": id, "nodes": [2], "key": [1, 0], "translation": [5.0, 0.0]}));
    let copy = ok(&mut session, "parameter.duplicate_flip", json!({"id": id}));
    let nodes: BTreeSet<u64> = copy["bindings"].as_array().unwrap().iter().map(|binding| binding["node"].as_u64().unwrap()).collect();
    assert_eq!(nodes, BTreeSet::from([3]));

    for (pairs, message) in [
        (json!([[2, 2]]), "node 2 is in more than one place of pairs"),
        (json!([[2, 3], [3, 4]]), "node 3 is in more than one place of pairs"),
        (json!([[2, 77]]), "node 77 was not found"),
        (json!([[2]]), "pairs must be a list of pairs of node UUIDs"),
    ] {
        assert_eq!(refused(&mut session, "flip_pairs.set", json!({"pairs": pairs})), message);
    }
    let revision = session.snapshot()["revision"].as_u64().unwrap();
    refused(&mut session, "flip_pairs.set", json!({"pairs": [], "expectedRevision": revision - 1}));
    assert_eq!(ok(&mut session, "flip_pairs.set", json!({"pairs": [[2, 3]]}))["changed"], false);
    ok(&mut session, "flip_pairs.set", json!({"pairs": [], "expectedRevision": revision}));
    assert_eq!(read(&mut session), json!([]));
    ok(&mut session, "undo", json!({}));
    assert_eq!(read(&mut session), json!([[2, 3]]));
}

#[test]
fn a_compact_physics_step_answers_the_values_without_the_model() {
    let pendulum = json!({"uuid": 5, "name": "Sway", "type": "SimplePhysics", "enabled": true, "zsort": 0.0,
        "transform": transform(40.0, 0.0, 0.0, [1.0, 1.0]), "children": [], "param": 7, "model_type": "Pendulum",
        "map_mode": "AngleLength", "gravity": 1.0, "length": 100.0, "frequency": 1.0, "angle_damping": 0.5,
        "length_damping": 0.5, "output_scale": [1.0, 1.0], "local_only": false});
    let mut session = session_from(json!([pendulum]), parameter(json!([])));
    ok(&mut session, "physics.step", json!({"dt": 0.05}));
    let mut twin = session_from(json!([pendulum]), parameter(json!([])));
    ok(&mut twin, "physics.step", json!({"dt": 0.05, "compact": false}));
    assert_eq!(session.snapshot(), twin.snapshot());
    for session in [&mut session, &mut twin] {
        ok(session, "node.transform", json!({"id": 5, "rotation": [0.0, 0.0, 1.0], "translation": [-90.0, 30.0, 0.0]}));
    }
    let full = ok(&mut twin, "physics.step", json!({"dt": 0.05}));
    let reply = tool(&mut session, "physics_step", json!({"dt": 0.05, "compact": true}))["structuredContent"].clone();
    for key in ["revision", "documentFormat", "values", "physics"] {
        assert_eq!(reply[key], full[key], "{key}");
    }
    assert_eq!(reply["physics"]["active"], true);
    assert_ne!(reply["values"]["7"][0], 0.0, "the pendulum swings");
    assert!(reply.get("model").is_none() && full.get("model").is_some());
    refused(&mut session, "physics.step", json!({"dt": 0.05, "compact": 1}));
    assert!(ok(&mut session, "physics.step", json!({"dt": 0.05, "compact": true})).get("model").is_none());
    assert!(ok(&mut session, "physics.step", json!({"dt": 0.05})).get("model").is_some());
}

/// A camera of 32 by 32 over a square and a clip of 4 frames.
fn clip() -> Session {
    let mut model = model(json!([square(2, 0.0, 0.0, 0.0),
        {"uuid": 6, "name": "Main", "type": "Camera", "enabled": true, "zsort": 0.0, "lockToRoot": false, "pinToMesh": false,
            "transform": transform(5.0, 5.0, 0.0, [1.0, 1.0]), "children": [], "viewport": [32.0, 32.0]}]), json!([]));
    model["animations"] = json!({"Idle": {"length": 4, "timestep": 0.25, "additive": false, "animationWeight": 1.0,
        "leadIn": -1, "leadOut": -1, "lanes": []}});
    let mut session = Session::new();
    ok(&mut session, "new", json!({"model": model}));
    session
}

#[test]
fn a_video_takes_a_bit_rate_and_a_pixel_format() {
    let mut session = clip();
    let file = directory().join("clip.mp4");
    let plan = |session: &mut Session, extra: Value| -> Vec<String> {
        let mut request = json!({"path": file});
        request.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let args: Vec<String> = serde_json::from_value(ok(session, "export.video.command", request)["args"].clone()).unwrap();
        let codec = args.iter().rposition(|arg| arg == "-vcodec").map_or(args.len() - 1, |at| at + 1);
        args[codec..args.len() - 1].to_vec()
    };
    assert_eq!(plan(&mut session, json!({"preset": "mp4", "bitrateKbps": 5000, "pixelFormat": "yuv444p"})).join(" "),
        "libx264 -movflags +faststart -vf pad=ceil(iw/2)*2:ceil(ih/2)*2 -b:v 5000k -pix_fmt yuv444p");
    assert_eq!(plan(&mut session, json!({"preset": "webm", "bitrateKbps": 100})), ["libvpx-vp9", "-b:v", "100k"]);
    assert_eq!(plan(&mut session, json!({"codec": "mpeg4", "bitrateKbps": 200_000, "pixelFormat": null})), ["mpeg4", "-b:v", "200000k"]);
    session.set_video_ffmpeg_options("-b:v 9M");
    assert_eq!(plan(&mut session, json!({"preset": "webm", "bitrateKbps": 100})), ["libvpx-vp9", "-b:v", "100k", "-b:v", "9M"]);

    for (extra, message) in [
        (json!({"bitrateKbps": 99}), "bitrateKbps must be an integer from 100 to 200000"),
        (json!({"bitrateKbps": 200_001}), "bitrateKbps must be an integer from 100 to 200000"),
        (json!({"pixelFormat": "yuv420p -y /etc/passwd"}), "pixelFormat must be one of "),
        (json!({"pixelFormat": "yuva420p"}), "pixelFormat yuva420p has an alpha channel, but transparency is false"),
        (json!({"pixelFormat": "yuv420p", "transparency": true}), "pixelFormat yuv420p has no alpha channel, but transparency is true"),
        (json!({"preset": "webm", "pixelFormat": "yuva444p10le", "transparency": true}), "the webm preset keeps transparency as yuva420p only"),
        (json!({"preset": "mov", "bitrateKbps": 500}), "bitrateKbps and pixelFormat do not apply"),
        (json!({"codec": "png", "pixelFormat": "yuv420p"}), "bitrateKbps and pixelFormat do not apply"),
        (json!({"ffmpeg_options": "-crf 1"}), "ffmpeg_options cannot be set by a request"),
    ] {
        let mut request = json!({"path": file});
        request.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        for op in ["export.video.command", "export.video.start"] {
            let refusal = refused(&mut session, op, request.clone());
            assert!(refusal.starts_with(message), "{extra}: {refusal}");
        }
    }
    for name in ["export_video_start", "export_video_command"] {
        let declared = schema(name);
        assert_eq!((&declared["bitrateKbps"]["minimum"], &declared["bitrateKbps"]["maximum"]), (&json!(100), &json!(200_000)));
        assert_eq!(declared["pixelFormat"]["enum"].as_array().unwrap().len(), 8);
    }
}

/// `cargo test --test agent_gaps -- --ignored real_ffmpeg`
#[test]
#[ignore = "needs real ffmpeg and ffprobe"]
fn real_ffmpeg_writes_the_bit_rate_and_the_pixel_format() {
    let program = |variable: &str, name: &str| std::env::var(variable).unwrap_or_else(|_| name.into());
    let mut session = clip();
    session.set_video_encoder(&program("SOUL2D_FFMPEG", "ffmpeg"));
    let dir = directory();
    for (preset, transparency, format) in [("mp4", false, "yuv444p"), ("mp4", false, "yuv420p10le"), ("mp4", false, "yuv444p10le"),
        ("webm", false, "yuv422p"), ("webm", true, "yuva420p")] {
        let file = dir.join(format!("{format}.{preset}"));
        let job = ok(&mut session, "export.video.start", json!({"path": file, "preset": preset, "transparency": transparency,
            "bitrateKbps": 5000, "pixelFormat": format}))["job"].clone();
        let status = settled(&mut session, "export.video.status", &job);
        assert_eq!(status["state"], "finished", "{status}");
        let read = std::process::Command::new(program("SOUL2D_FFPROBE", "ffprobe"))
            .args(["-v", "error", "-show_entries", "stream=pix_fmt:stream_tags=alpha_mode", "-of", "csv=p=0"]).arg(&file).output().unwrap();
        // The VP9 decoder of ffprobe leaves the alpha to a tag.
        let expected = if transparency { "yuv420p,1" } else { format };
        assert_eq!(String::from_utf8_lossy(&read.stdout).trim(), expected);
        if preset == "mp4" {
            // x264 writes its settings into the file.
            let bytes = std::fs::read(&file).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.contains("rc=abr") && text.contains("bitrate=5000"), "{format}");
        }
    }
}

fn settled(session: &mut Session, op: &str, job: &Value) -> Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let status = ok(session, op, json!({"job": job}));
        if status["state"] != "running" {
            return status;
        }
        assert!(std::time::Instant::now() < deadline, "{status}");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn lip_sync_jobs_are_listed_and_the_openness_preset_fills_the_shapes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = directory();
    let (wav, analyzer) = (dir.join("voice.wav"), dir.join("rhubarb"));
    std::fs::write(&wav, b"RIFF\x24\0\0\0WAVEfmt \0\0\0\0").unwrap();
    let cues: Vec<Value> = "ABCDEFGHX".chars().enumerate()
        .map(|(at, shape)| json!({"start": at as f64 * 0.125, "end": (at + 1) as f64 * 0.125, "value": shape.to_string()})).collect();
    let answer = json!({"metadata": {"soundFile": "SOUND", "duration": 1.125}, "mouthCues": cues}).to_string().replace("SOUND", "'\"$last\"'");
    std::fs::write(&analyzer, format!("#!/bin/sh\nfor last in \"$@\"; do :; done\nwhile [ ! -f '{}/go' ]; do sleep 0.01; done\necho '{answer}'\n",
        dir.display())).unwrap();
    std::fs::set_permissions(&analyzer, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut param = parameter(json!([]));
    param[0]["min"][0] = json!(-0.1);
    param[0]["max"][0] = json!(0.3);
    param[0]["defaults"][0] = json!(0.0);
    let mut model = model(json!([]), param);
    model["animations"] = json!({"Talk": {"length": 20, "timestep": 0.125, "additive": false, "animationWeight": 1.0,
        "leadIn": -1, "leadOut": -1, "lanes": [], "audio": [{"path": wav, "frame": 0}]}});
    let mut session = Session::new();
    ok(&mut session, "new", json!({"model": model}));
    session.set_motion_sync_analyzer(analyzer.to_str().unwrap());

    let jobs = |session: &mut Session| tool(session, "animation_motionsync_status", json!({}))["structuredContent"]["jobs"].clone();
    assert_eq!(jobs(&mut session), json!([]));
    let job = ok(&mut session, "animation.motionsync.start", json!({"path": wav}))["job"].clone();
    let running = jobs(&mut session);
    assert_eq!((running.as_array().unwrap().len(), &running[0]["job"], &running[0]["state"]), (1, &job, &json!("running")));
    let message = refused(&mut session, "animation.motionsync.start", json!({"path": wav}));
    assert!(message.contains(&format!("cancel job {job}")), "{message}");
    std::fs::write(dir.join("go"), "").unwrap();
    let status = settled(&mut session, "animation.motionsync.status", &job);
    assert_eq!((&status["state"], status["cues"].as_array().unwrap().len()), (&json!("finished"), 9), "{status}");
    let listed = jobs(&mut session)[0].clone();
    assert_eq!((&listed["state"], &listed["duration"], listed.get("cues")), (&json!("finished"), &json!(1.125), None));

    let bake = |mapping: Value| json!({"name": "Talk", "job": job, "audio_index": 0, "to": 8, "mappings": [mapping]});
    let reply = tool(&mut session, "animation_motionsync_bake", bake(json!({"parameter": 7, "axis": 0, "preset": "openness"})));
    assert_eq!(reply["isError"], false, "{reply}");
    let lane = session.snapshot()["model"]["animations"]["Talk"]["lanes"][0].clone();
    let keys: Vec<f64> = lane["keyframes"].as_array().unwrap().iter().map(|key| key["value"].as_f64().unwrap()).collect();
    assert_near(&keys, &[0.0, 0.25, 0.6, 1.0, 0.6, 0.25, 0.2, 0.6, 0.0].map(|open| -0.1 + 0.4 * open));

    for (mapping, message) in [
        (json!({"parameter": 7, "axis": 0, "preset": "wide"}), "mappings[0].preset must be openness"),
        (json!({"parameter": 7, "axis": 0, "preset": "openness", "shapes": {}}), "mappings[0]: give shapes or preset, not both"),
        (json!({"parameter": 7, "axis": 0}), "mappings[0].shapes must be an object with every shape value"),
    ] {
        assert_eq!(refused(&mut session, "animation.motionsync.bake", bake(mapping)), message);
    }
}

/// The window's Linked preview plays image, guide and sound tracks without a model. `live2d_animation_sample` gives a
/// client the same rows; `live2d_animation_seek` moves the parameters of a model, so it needs one.
#[test]
fn linked_tracks_are_sampled_without_a_model() {
    let picture = directory().join("guide.png");
    image::RgbaImage::from_pixel(4, 3, image::Rgba([40, 70, 90, 200])).save(&picture).unwrap();
    let mut session = Session::new();
    let mut edit = |name: &str, mut arguments: Value| {
        arguments["expectedRevision"] = session.snapshot()["revision"].clone();
        let reply = tool(&mut session, name, arguments);
        assert_eq!(reply["isError"], false, "{name}: {reply}");
        reply["structuredContent"].clone()
    };
    let scene = edit("live2d_animation_create", json!({"name": "Scene", "fps": 30, "durationFrames": 60}))["sceneGuid"].clone();
    let picture = edit("live2d_animation_image_resource_add", json!({"imagePath": picture}))["resourceGuid"].clone();
    edit("live2d_animation_track_add", json!({"sceneGuid": scene, "resourceGuid": picture, "name": "Backdrop"}));
    let sample = ok(&mut session, "live2d.animation.sample", json!({"sceneGuid": scene, "frame": 12}));
    assert_eq!((&sample["frame"], &sample["tracks"][0]["name"], &sample["tracks"][0]["active"]),
        (&json!(12.0), &json!("Backdrop"), &json!(true)));
    let model = session.snapshot()["model"].clone();
    assert_eq!(sample, soul2d_core::sample_linked_tracks(&model, scene.as_str().unwrap(), 12.0).unwrap());
    refused(&mut session, "live2d.animation.seek", json!({"sceneGuid": scene, "frame": 12}));
}
