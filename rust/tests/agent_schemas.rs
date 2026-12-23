//! What an agent can rely on in every tool definition, and what a call that does not fit its definition gets back.

use serde_json::{json, Map, Value};
use soul2d_core::caller::{Caller, PROTOCOLS};
use soul2d_core::Session;

fn send(session: &mut Session, protocol: &str, method: &str, params: Value) -> Value {
    session.with_caller(Caller::mcp(Some(protocol), "agent"), |session| {
        session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})).unwrap()
    })
}

fn call(session: &mut Session, name: &str, arguments: Value) -> Value {
    send(session, "2025-06-18", "tools/call", json!({"name": name, "arguments": arguments}))["result"].clone()
}

/// Every tool, as a client that knows only the oldest protocol lists them.
fn tools() -> Vec<Value> {
    let reply = send(&mut Session::new(), "2024-11-05", "tools/list", json!({}));
    reply["result"]["tools"].as_array().unwrap().clone()
}

fn keys(tool: &Value) -> &Map<String, Value> {
    tool["inputSchema"]["properties"].as_object().unwrap()
}

/// The `error` object of a refused call, which repeats the text.
fn error(result: &Value) -> Value {
    assert_eq!(result["isError"], true, "{result}");
    let error = result["structuredContent"]["error"].clone();
    assert_eq!(error["message"], result["content"][0]["text"], "{result}");
    error
}

#[test]
fn every_tool_refuses_an_argument_it_does_not_declare() {
    let mut session = Session::new();
    let before = session.snapshot();
    for tool in tools() {
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["inputSchema"]["type"], "object", "{name}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{name}");
        // The Studio checks the arguments of its own tools, and tool_call is unwrapped before it is checked.
        if name.starts_with("studio_") || name == "tool_call" {
            continue;
        }
        let mut arguments: Map<String, Value> = tool["inputSchema"]["required"].as_array().into_iter().flatten()
            .map(|key| (key.as_str().unwrap().to_owned(), Value::Null)).collect();
        arguments.insert("zzz".into(), json!(1));
        let error = error(&call(&mut session, name, Value::Object(arguments)));
        // Without a window these are refused whatever they are called with.
        if name.starts_with("editor_") && error["code"] == "needs_editor" {
            continue;
        }
        assert_eq!(error["code"], "invalid_argument", "{name}: {error}");
        assert_eq!(error["message"], format!("unknown argument(s) for {name}: zzz"));
        assert_eq!(error["details"]["unknown"], json!(["zzz"]), "{name}");
        assert_eq!(error["details"]["allowed"], json!(keys(&tool).keys().collect::<Vec<_>>()), "{name}");
    }
    assert_eq!(session.snapshot(), before);
}

#[test]
fn a_misspelled_name_gets_the_nearest_one_and_a_long_one_is_cut() {
    let mut session = Session::new();
    let refused = error(&call(&mut session, "node_transform", json!({"id": 1, "expectedRevison": 0, "scal": [1, 1]})));
    assert_eq!(refused["message"], "unknown argument(s) for node_transform: \
        expectedRevison (did you mean expectedRevision?), scal (did you mean scale?)");
    let refused = error(&call(&mut session, "node_rename", json!({"id": 1, "nmae": "A"})));
    assert_eq!(refused["message"], "unknown argument(s) for node_rename: nmae (did you mean name?)");
    let refused = error(&call(&mut session, "node_transfrom", json!({})));
    assert_eq!((refused["code"].as_str(), &refused["details"]["suggestions"]), (Some("unknown_tool"), &json!(["node_transform"])));
    assert_eq!(refused["message"], "unknown tool: node_transfrom (did you mean node_transform?)");

    let long = "q".repeat(500);
    for refused in [call(&mut session, &long, json!({})), call(&mut session, "undo", json!({long.as_str(): 1}))] {
        let text = error(&refused).to_string();
        assert!(text.contains(&"q".repeat(48)) && !text.contains(&"q".repeat(49)), "{text}");
    }
}

#[test]
fn a_missing_argument_and_a_failed_operation_carry_the_error_object() {
    let mut session = Session::new();
    let missing = error(&call(&mut session, "node_rename", json!({"id": 5})));
    assert_eq!((&missing["code"], &missing["details"]), (&json!("invalid_argument"), &json!({"missing": ["name"]})));
    assert_eq!(error(&call(&mut session, "node_get", json!({"id": 5})))["code"], "not_found");
    assert_eq!(error(&call(&mut session, "undo", json!([])))["code"], "invalid_argument");
}

#[test]
fn every_document_edit_takes_a_revision_and_every_core_tool_a_reply_size() {
    let mut session = Session::new();
    let manifest = soul2d_core::manifest::build();
    let mut edits = 0;
    for row in manifest["commands"].as_array().unwrap() {
        let (name, properties) = (row["id"].as_str().unwrap(), row["inputSchema"]["properties"].as_object().unwrap());
        if name.starts_with("editor_") || name.starts_with("studio_") {
            continue;
        }
        if row["effect"] == "document-edit" {
            edits += 1;
            assert_eq!(properties["expectedRevision"]["type"], "integer", "{name}");
            assert!(properties.contains_key("reply"), "{name}");
        }
    }
    assert!(edits > 200, "only {edits} document edits");
    let created = call(&mut session, "node_create", json!({"className": "Node", "name": "A", "expectedRevision": 7}));
    assert_eq!(error(&created)["code"], "revision_conflict");
}

#[test]
fn a_tool_call_runs_the_tool_it_carries() {
    let mut session = Session::new();
    let created = call(&mut session, "tool_call", json!({"name": "node_create", "arguments": {"className": "Node", "name": "A"}}));
    assert_eq!(created["isError"], false, "{created}");
    assert_eq!(session.snapshot()["model"]["nodes"]["children"][0]["name"], "A");
    let refused = error(&call(&mut session, "tool_call", json!({"name": "node_rename", "arguments": {"id": 1, "name": "B", "nam": 1}})));
    assert_eq!(refused["message"], "unknown argument(s) for node_rename: nam (did you mean name?)");
}

#[test]
fn a_host_answers_the_version_it_was_asked_for_or_its_newest() {
    let mut session = Session::new();
    let mut version = |params: Value| send(&mut session, "2024-11-05", "initialize", params)["result"]["protocolVersion"].clone();
    for known in PROTOCOLS {
        assert_eq!(version(json!({"protocolVersion": known})), known);
    }
    assert_eq!(version(json!({"protocolVersion": "2099-01-01"})), PROTOCOLS[PROTOCOLS.len() - 1]);
    let answer = send(&mut session, "2025-06-18", "initialize", json!({"protocolVersion": "2025-06-18"}));
    let instructions = answer["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("expectedRevision") && instructions.contains("studio_"), "{instructions}");
}

#[test]
fn titles_and_annotations_are_for_clients_that_know_them() {
    assert!(tools().iter().all(|tool| tool.get("title").is_none() && tool.get("annotations").is_none()));
    let reply = send(&mut Session::new(), "2025-06-18", "tools/list", json!({}));
    let listed = reply["result"]["tools"].as_array().unwrap();
    for tool in listed {
        let hints = tool["annotations"].as_object().unwrap_or_else(|| panic!("{} has no annotations", tool["name"]));
        for hint in ["readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint"] {
            assert!(hints[hint].is_boolean(), "{} {hint}", tool["name"]);
        }
        assert!(tool["title"].as_str().is_some_and(|title| !title.contains('_')), "{}", tool["name"]);
    }
    let hint = |name: &str, hint: &str| {
        listed.iter().find(|tool| tool["name"] == name).unwrap_or_else(|| panic!("{name}"))["annotations"][hint].clone()
    };
    assert_eq!((hint("nodes_list", "readOnlyHint"), hint("nodes_list", "destructiveHint")), (json!(true), json!(false)));
    assert_eq!((hint("node_create", "readOnlyHint"), hint("node_create", "idempotentHint")), (json!(false), json!(false)));
    assert_eq!((hint("open", "destructiveHint"), hint("open", "readOnlyHint")), (json!(true), json!(false)));
    assert_eq!((hint("split_close", "destructiveHint"), hint("tool_call", "openWorldHint")), (json!(true), json!(true)));
    // Repeated without an index, this adds another label.
    assert_eq!((hint("animation_set", "idempotentHint"), hint("animation_bookmark_set", "idempotentHint")), (json!(true), json!(false)));
}
