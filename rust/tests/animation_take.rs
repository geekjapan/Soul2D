use serde_json::{json, Value};
use soul2d_core::Session;

fn ok(session: &mut Session, request: Value) -> Value {
    let mut response = session.handle_request(&request);
    assert_eq!(response["succeeded"], true, "{response}");
    response["result"].take()
}

fn session() -> Session {
    let mut session = Session::new();
    let mut model = session.snapshot()["model"].take();
    model["param"] = json!([
        {"uuid": 13, "name": "Mouth", "min": [-1, 0], "max": [1, 1]},
        {"groupUUID": 14, "name": "Face", "children": [
            {"uuid": 15, "name": "Gaze", "is_vec2": true, "min": [-1, -1], "max": [1, 1]}
        ]},
        {"uuid": 16, "name": "Turn", "repeat": true, "min": [-1, 0], "max": [1, 0]}
    ]);
    ok(&mut session, json!({"op": "new", "model": model}));
    ok(&mut session, json!({"op": "animation.create", "name": "Source"}));
    session
}

fn take() -> Value {
    json!({"op": "animation.take.import", "name": "Take", "durationMs": 1000, "samples": [
        {"ms": 0, "values": {"13": [-0.75, 0], "15": [0.25, -0.5]}},
        {"ms": 12, "values": {"13": [-0.5, 0]}},
        {"ms": 33, "values": {"15": [0.75, 0.25]}},
        {"ms": 67, "values": {"13": [0.5, 0]}},
        {"ms": 1000, "values": {"15": [-0.25, 0.75]}}
    ]})
}

#[test]
fn import_coalesces_per_parameter_and_makes_one_undoable_editable_clip() {
    let mut session = session();
    let before = session.snapshot();
    let report = ok(&mut session, take());
    assert_eq!(report, json!({"name": "Take", "length": 30, "keys": 8, "lanes": 3}));
    let after = session.snapshot();
    assert_eq!(after["revision"].as_u64().unwrap(), before["revision"].as_u64().unwrap() + 1);
    assert_eq!(after["model"]["animations"]["Source"], before["model"]["animations"]["Source"]);
    assert_eq!(after["values"], before["values"]);
    let clip = &after["model"]["animations"]["Take"];
    assert_eq!(clip["timestep"], json!(1.0f32 / 30.0));
    for lane in clip["lanes"].as_array().unwrap() {
        assert_eq!(lane["interpolation"], "Linear");
        assert_eq!(lane["merge_mode"], "Forced");
    }
    let sample = |session: &mut Session, frame| {
        ok(session, json!({"op": "animation.sample", "name": "Take", "frame": frame}))["values"].take()
    };
    let start = sample(&mut session, 0);
    assert_eq!(start["13"], json!([-0.5, 0.0]));
    assert_eq!(start["15"], json!([0.25, -0.5]));
    assert_eq!(sample(&mut session, 1)["13"], json!([0.0, 0.0]));
    assert_eq!(sample(&mut session, 29)["15"], json!([-0.25, 0.75]));
    assert_eq!(ok(&mut session, json!({"op": "undo"}))["model"], before["model"]);
    assert_eq!(ok(&mut session, json!({"op": "redo"}))["model"], after["model"]);

    let edited = ok(&mut session, json!({"op": "animation.key.set", "name": "Take",
        "parameter": 15, "axis": 1, "frame": 1, "value": -1.0}));
    let mut expected = after["model"].clone();
    expected["animations"]["Take"]["lanes"][2]["keyframes"][1]["value"] = json!(-1.0);
    assert_eq!(edited["model"], expected);
}

#[test]
fn invalid_takes_preserve_the_document_revision_and_history() {
    let mut session = session();
    let before = session.snapshot();
    let mut reject = |request: Value| {
        let response = session.handle_request(&request);
        assert_eq!(response["succeeded"], false, "{request}");
        assert_ne!(response["message"], "internal panic while handling request");
        assert_eq!(session.snapshot(), before);
    };
    for (field, bad) in [
        ("name", json!("Source")), ("name", json!(" ")), ("fps", json!(0)), ("fps", json!(61)),
        ("durationMs", json!(0)), ("durationMs", json!(60001)), ("samples", json!([])),
        ("expectedRevision", json!(999)),
    ] {
        let mut request = take();
        request[field] = bad;
        reject(request);
    }
    for bad in [
        json!({"ms": 32, "values": {}}), json!({"ms": 1001, "values": {}}),
        json!({"ms": 34.5, "values": {}}), json!({"ms": 67}),
        json!({"ms": 67, "values": {"13": [null, 0]}}), json!({"ms": 67, "values": {"13": ["NaN", 0]}}),
        json!({"ms": 67, "values": {"13": [0, 0.5]}}), json!({"ms": 67, "values": {"15": [0, 2]}}),
        json!({"ms": 67, "values": {"15": [0]}}), json!({"ms": 67, "values": {"14": [0, 0]}}),
        json!({"ms": 67, "values": {"013": [0, 0]}}), json!({"ms": 67, "values": {"99": [0, 0]}}),
    ] {
        let mut request = take();
        request["samples"][3] = bad;
        reject(request);
    }
    let mut request = take();
    request["samples"] = Value::Array(vec![json!({"ms": 0, "values": {}}); 7_202]);
    reject(request);
}

#[test]
fn the_axis_budget_counts_coincident_input_before_merging() {
    let mut session = Session::new();
    let mut model = session.snapshot()["model"].take();
    let mut values = json!({});
    for id in 2..=19 {
        model["param"].as_array_mut().unwrap().push(json!({"uuid": id, "is_vec2": true}));
        values[id.to_string()] = json!([0.0, 0.0]);
    }
    ok(&mut session, json!({"op": "new", "model": model}));
    let before = session.snapshot();
    let mut request = take();
    request["samples"] = Value::Array(vec![json!({"ms": 0, "values": values}); 6_945]);
    let response = session.handle_request(&request);
    assert_eq!(response["succeeded"], false);
    assert!(response["message"].as_str().unwrap().contains("250000"));
    assert_eq!(session.snapshot(), before);
}

#[test]
fn mcp_imports_static_segments_and_wraps_repeating_controls() {
    let mut session = session();
    let mut call = |arguments: Value| {
        session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "animation_take_import", "arguments": arguments}})).unwrap()["result"].take()
    };
    let empty = json!({"name": "Away", "durationMs": 60000, "fps": 60, "samples": [{"ms": 0, "values": {}}]});
    let result = call(empty.clone());
    assert_eq!(result["structuredContent"], json!({"name": "Away", "length": 3600, "keys": 0, "lanes": 0}));
    assert_eq!(call(empty)["isError"], true);
    assert_eq!(call(json!({"name": "Missing", "durationMs": 1}))["isError"], true);
    let result = call(json!({"name": "Spin", "durationMs": 1, "samples": [{"ms": 1, "values": {"16": [3.5, 0]}}]}));
    assert_eq!(result["structuredContent"], json!({"name": "Spin", "length": 1, "keys": 1, "lanes": 1}));
    let sampled = ok(&mut session, json!({"op": "animation.sample", "name": "Spin", "frame": 0}));
    assert_eq!(sampled["values"]["16"], json!([-0.5, 0.0]));
}
