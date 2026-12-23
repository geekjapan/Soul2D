//! What an agent relies on when it edits: one revision check in front of every edit, a counter for the preview, and
//! replies of the size its protocol version stands for.

use serde_json::{json, Map, Value};
use soul2d_core::caller::Caller;
use soul2d_core::Session;

const CONFLICT: &str = "model edit revision conflict";
const OLD: Option<&str> = Some("2024-11-05");
const MODERN: Option<&str> = Some("2025-06-18");

fn run(session: &mut Session, request: Value) -> Value {
    let response = session.handle_request(&request);
    assert_eq!(response["succeeded"], true, "{request}: {response}");
    response["result"].clone()
}

fn run_as(session: &mut Session, protocol: Option<&str>, request: Value) -> Value {
    session.with_caller(Caller::mcp(protocol, "agent"), |session| run(session, request))
}

fn call(name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

fn text(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap_or_default()
}

/// Two parts with a mesh and a parameter that binds the first, after an animation named Turn.
fn model() -> (Session, u64, u64) {
    let mut session = Session::new();
    let verts: Vec<f64> = (0..600).map(f64::from).collect();
    let part = |id: u32| json!({"uuid": id, "name": format!("Part {id}"), "type": "Part", "enabled": true, "zsort": 0.0,
        "transform": {"trans": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
        "lockToRoot": false, "pinToMesh": false, "children": [], "textures": [],
        "mesh": {"verts": verts, "uvs": verts, "indices": [0, 1, 2], "origin": [0.0, 0.0]}});
    run(&mut session, json!({"op": "new", "model": {"meta": {"name": "agent"}, "param": [], "animations": {},
        "nodes": {"uuid": 1, "name": "Root", "type": "Node", "enabled": true, "zsort": 0.0,
            "transform": {"trans": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
            "lockToRoot": false, "pinToMesh": false, "children": [part(2), part(3)]}}}));
    let parameter = run(&mut session, json!({"op": "parameter.create", "dimensions": 1, "name": "Head X"}))["uuid"].as_u64().unwrap();
    run(&mut session, json!({"op": "binding.set_trs", "parameter": parameter, "nodes": [2], "translation": [5.0, 0.0], "key": [1, 0]}));
    run(&mut session, json!({"op": "animation.create", "name": "Turn", "length": 60, "timestep": 0.016}));
    (session, 2, parameter)
}

/// A value that `schema` accepts. No file is at the path that stands for every string.
fn sample(schema: &Value) -> Value {
    if let Some(first) = schema["enum"].as_array().and_then(|values| values.first()) {
        return first.clone();
    }
    match schema["type"].as_str() {
        Some("integer" | "number") => json!(schema["minimum"].as_f64().map_or(1, |minimum| minimum.max(1.0) as u64)),
        Some("boolean") => json!(false),
        Some("array") => json!(vec![sample(&schema["items"]); schema["minItems"].as_u64().unwrap_or(1) as usize]),
        Some("object") => json!({}),
        _ => json!("/nonexistent/soul2d/agent"),
    }
}

/// The required arguments of `tool`, and those a D alias asks for without listing them as required.
fn arguments(tool: &Value, revision: u64) -> Value {
    let schema = &tool["inputSchema"];
    let required = schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str);
    let mut arguments: Map<String, Value> = required.map(|key| (key.to_owned(), sample(&schema["properties"][key]))).collect();
    if schema["properties"].get("context").is_some() {
        arguments.insert("context".into(), json!({"nodes": [2]}));
    }
    if schema["properties"].get("newNames").is_some() {
        arguments.insert("newNames".into(), json!(["Agent"]));
    }
    if tool["id"].as_str().unwrap().starts_with("DepthBoneCommand_") {
        for key in ["parent", "root", "bone"].iter().filter(|key| schema["properties"].get(**key).is_some()) {
            arguments.insert((*key).to_owned(), json!(2));
        }
    }
    arguments.insert("expectedRevision".into(), json!(revision));
    Value::Object(arguments)
}

fn guarded(tool: &Value) -> bool {
    const NAMED: [&str; 8] =
        ["undo", "redo", "history_goto", "history_clear", "history_limit_set", "save", "values_set", "value_set"];
    tool["headless_ok"] == true
        && (NAMED.iter().any(|name| tool["id"] == *name)
            || matches!(tool["effect"].as_str(), Some("document-edit" | "import" | "project-reset")))
}

#[test]
fn every_guarded_tool_refuses_a_stale_revision_and_takes_the_current_one() {
    let manifest = soul2d_core::manifest::build();
    let tools: Vec<&Value> = manifest["commands"].as_array().unwrap().iter().filter(|tool| guarded(tool)).collect();
    assert!(tools.len() > 300, "{} tools", tools.len());
    let (mut session, _, _) = model();
    let before = session.snapshot();
    let revision = before["revision"].as_u64().unwrap();
    let mut wrong = Vec::new();
    for tool in &tools {
        let name = tool["id"].as_str().unwrap();
        for stale in [revision - 1, revision + 1] {
            let reply = session.handle_mcp(&call(name, arguments(tool, stale))).unwrap();
            if reply["result"]["isError"] != true || text(&reply) != CONFLICT {
                wrong.push(format!("{name}: {}", text(&reply).chars().take(120).collect::<String>()));
            }
        }
        assert_eq!(session.snapshot(), before, "{name}");
        // The operation may refuse the made-up arguments, but not for the revision.
        let (mut fresh, _, _) = model();
        let reply = fresh.handle_mcp(&call(name, arguments(tool, revision))).unwrap();
        if reply["result"]["isError"] == true && text(&reply).to_lowercase().contains("revision") {
            wrong.push(format!("{name} at the current revision: {}", text(&reply)));
        }
    }
    assert!(wrong.is_empty(), "{} of {} tools:\n{}", wrong.len(), tools.len(), wrong.join("\n"));
}

#[test]
fn a_revision_that_is_no_number_is_refused_and_a_missing_one_is_not() {
    let (mut session, node, _) = model();
    let before = session.snapshot();
    for op in ["undo", "rig.set_rest", "save", "value.set"] {
        for revision in [json!("5"), json!(-1), json!(1.5), json!(null)] {
            let reply = session.handle_request(&json!({"op": op, "expectedRevision": revision}));
            assert_eq!(reply["message"], "expectedRevision must be an unsigned integer", "{op} {revision}");
        }
    }
    assert_eq!(session.snapshot(), before);
    run(&mut session, json!({"op": "node.rename", "id": node, "name": "Free"}));
}

#[test]
fn the_pose_revision_moves_with_the_preview_and_the_document_and_survives_a_new_one() {
    let (mut session, node, parameter) = model();
    let read = |session: &mut Session| {
        let state = run_as(session, MODERN, json!({"op": "history.summary"}));
        (state["revision"].as_u64().unwrap(), state["poseRevision"].as_u64().unwrap())
    };
    let start = read(&mut session);
    assert_eq!(read(&mut session), start, "a read moves nothing");
    run(&mut session, json!({"op": "value.set", "id": parameter, "value": [0.5, 0.0]}));
    assert_eq!(read(&mut session), (start.0, start.1 + 1));
    assert_eq!(session.handle_request(&json!({"op": "value.set", "id": 999, "value": [0.5, 0.0]}))["succeeded"], false);
    assert_eq!(read(&mut session), (start.0, start.1 + 1));
    run(&mut session, json!({"op": "node.rename", "id": node, "name": "Moved"}));
    assert_eq!(read(&mut session), (start.0 + 1, start.1 + 2));
    for (count, op) in (2..).zip(["undo", "redo", "values.reset", "new"]) {
        let reply = run_as(&mut session, MODERN, json!({"op": op}));
        let now = read(&mut session);
        assert_eq!(now.1, start.1 + count + 1, "{op}");
        assert_eq!((reply["revision"].as_u64(), reply["poseRevision"].as_u64()), (Some(now.0), Some(now.1)), "{op}");
    }
}

#[test]
fn the_history_names_the_client_of_each_edit() {
    let (mut session, node, _) = model();
    run_as(&mut session, MODERN, json!({"op": "node.rename", "id": node, "name": "By the agent"}));
    run(&mut session, json!({"op": "node.rename", "id": node, "name": "By a person"}));
    let modern = run_as(&mut session, MODERN, json!({"op": "history.summary"}));
    let clients: Vec<&str> = modern["states"].as_array().unwrap().iter().rev().take(3).map(|state| state["client"].as_str().unwrap()).collect();
    assert_eq!(clients, ["", "agent", ""]);
    let old = run_as(&mut session, OLD, json!({"op": "history.summary"}));
    assert_eq!(old["states"][0].as_object().unwrap().keys().collect::<Vec<_>>(), ["applied", "current", "index", "label"]);
    assert!(old.get("poseRevision").is_none());
    // The state that is kept stands for no edit any more.
    run_as(&mut session, MODERN, json!({"op": "node.rename", "id": node, "name": "Kept"}));
    run(&mut session, json!({"op": "history.clear"}));
    let cleared = run_as(&mut session, MODERN, json!({"op": "history.summary"}));
    assert_eq!((&cleared["states"][0]["label"], &cleared["states"][0]["client"]), (&json!(""), &json!("")));
}

#[test]
fn an_old_caller_gets_the_reply_of_the_library_and_a_modern_one_a_short_one() {
    let requests = |node: u64, parameter: u64| [
        json!({"op": "animation.seek", "name": "Turn", "frame": 3}),
        json!({"op": "node.rename", "id": node, "name": "Renamed"}),
        json!({"op": "parameter.rename", "id": parameter, "name": "Head"}),
        json!({"op": "undo"}),
        json!({"op": "values.reset"}),
    ];
    let (mut library, node, parameter) = model();
    let (mut old, _, _) = model();
    let (mut modern, _, _) = model();
    for request in requests(node, parameter) {
        let full = run(&mut library, request.clone());
        assert!(full.to_string().len() > 100);
        assert_eq!(run_as(&mut old, OLD, request.clone()), full, "{request}");
        let short = run_as(&mut modern, MODERN, request.clone());
        assert!(short.to_string().len() < 8192, "{request}: {}", short.to_string().len());
        assert!(short["revision"].is_u64() && short["poseRevision"].is_u64(), "{short}");
        assert_eq!(modern.snapshot(), library.snapshot(), "{request}");
        if short.get("omitted").is_some() {
            assert_eq!(missing_unsaid(&full, &short), Vec::<String>::new(), "{request}");
        }
    }
}

/// The keys of the snapshot `full`, and of the objects in it, that `short` neither has nor names in `omitted`.
fn missing_unsaid(full: &Value, short: &Value) -> Vec<String> {
    let mut missing = Vec::new();
    for (key, value) in full.as_object().unwrap() {
        match short.get(key) {
            None => missing.push(key.clone()),
            Some(kept) => missing.extend(value.as_object().into_iter().flat_map(Map::keys)
                .filter(|part| kept.get(part).is_none()).map(|part| format!("{key}.{part}"))),
        }
    }
    missing.retain(|name| !short["omitted"].as_array().unwrap().iter().any(|omitted| omitted == name.as_str()));
    missing
}

#[test]
fn a_short_snapshot_says_what_it_leaves_out_of_a_live2d_document_and_of_a_moving_one() {
    let mut session = Session::new();
    let create = json!({"op": "live2d.animation.create", "name": "Clip", "fps": 30, "durationFrames": 30, "expectedRevision": 0});
    let short = run_as(&mut session, MODERN, create);
    assert_eq!(missing_unsaid(&session.snapshot(), &short), Vec::<String>::new());
    assert_eq!(short["nativePlayback"]["scenes"][0]["guid"], short["sceneGuid"], "{short}");
    let (mut session, _, _) = model();
    for request in [json!({"op": "random_pose.seek", "seed": 1, "time": 0.5}), json!({"op": "physics.step", "dt": 0.1})] {
        let short = run_as(&mut session, MODERN, request);
        assert_eq!(missing_unsaid(&session.snapshot(), &short), Vec::<String>::new());
    }
    assert_eq!(session.snapshot()["physics"]["active"], true);
    assert_eq!(run(&mut session, json!({"op": "snapshot", "reply": "brief"}))["physics"]["active"], true);
}

#[test]
fn a_short_node_or_parameter_says_what_changed() {
    let (mut session, node, parameter) = model();
    let moved = run_as(&mut session, MODERN, json!({"op": "node.transform", "id": node, "translation": [7, 8, 0], "zsort": 2}));
    assert_eq!(moved, json!({"uuid": node, "name": "Part 2", "type": "Part", "enabled": true, "childCount": 0, "zsort": 2.0,
        "transform": {"trans": [7.0, 8.0, 0.0], "rot": [0.0, 0.0, 0.0], "scale": [1.0, 1.0]},
        "revision": moved["revision"], "poseRevision": moved["poseRevision"]}));
    let named = run_as(&mut session, MODERN, json!({"op": "parameter.rename", "id": parameter, "name": "Head"}));
    assert_eq!(named, json!({"id": parameter, "name": "Head", "dimensions": 1, "min": [-1.0], "max": [1.0],
        "default": [0.0], "value": [0.0], "bindings": 2,
        "revision": named["revision"], "poseRevision": named["poseRevision"]}));
    let created = run_as(&mut session, MODERN, json!({"op": "node.create", "className": "Composite", "parent": 1, "name": "New"}));
    assert_eq!(created["created"][0], json!({"uuid": created["created"][0]["uuid"], "name": "New", "type": "Composite",
        "enabled": true, "childCount": 0}));
    // A read keeps its answer; a list becomes an object.
    assert!(run_as(&mut session, MODERN, json!({"op": "node.get", "id": node}))["mesh"].is_object());
    assert_eq!(run_as(&mut session, MODERN, json!({"op": "parameters"}))["items"][0]["name"], "Head");
}

#[test]
fn the_reply_argument_overrules_the_caller() {
    let (mut session, node, _) = model();
    let brief = run(&mut session, json!({"op": "undo", "reply": "brief"}));
    assert!(brief.get("model").is_none() && brief["poseRevision"].is_u64(), "{brief}");
    let full = run_as(&mut session, MODERN, json!({"op": "node.rename", "id": node, "name": "Full", "reply": "full"}));
    assert!(full["mesh"].is_object());
    assert!(run_as(&mut session, MODERN, json!({"op": "snapshot"}))["model"].is_object());
    assert!(run_as(&mut session, MODERN, json!({"op": "snapshot", "reply": "brief"})).get("model").is_none());
    let before = session.snapshot();
    let refused = session.handle_request(&json!({"op": "node.rename", "id": node, "name": "No", "reply": "short"}));
    assert_eq!(refused["message"], "reply must be full or brief");
    assert_eq!(session.snapshot(), before);
}

#[test]
fn unsaved_work_gives_way_to_a_new_animation_only_when_the_call_says_so() {
    let (mut session, _, _) = model();
    run(&mut session, json!({"op": "node.create", "className": "Node"}));
    let revision = session.snapshot()["revision"].as_u64().unwrap();
    let create = json!({"op": "live2d.animation.create", "name": "Clip", "fps": 30, "durationFrames": 30, "expectedRevision": revision});
    assert_eq!(session.handle_request(&create)["message"], "save current changes before creating an animation project");
    let mut discard = create;
    discard["discardUnsaved"] = json!(true);
    assert_eq!(run(&mut session, discard)["documentFormat"], "live2d.can3");
}
