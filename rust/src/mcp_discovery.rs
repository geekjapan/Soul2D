//! Finding a tool without reading the full list: `tool_search`, `tool_describe`, `tool_call` and the core profile.

use crate::api_error::ApiError;
use crate::caller::{Caller, ToolProfile};
use crate::mcp::ModuleTool;
use crate::{studio_host, Session};
use serde_json::{json, Value};

/// The everyday tools `?tools=core` lists, with every Studio tool (see [`in_core_profile`]). Some come with later
/// parts of the work on `doc/agent-control.md`.
const CORE_TOOLS: &[&str] = &[
    "tool_search", "tool_describe", "tool_call", "wait_for_change", "history_summary", "new", "open", "save",
    "import_psd", "nodes_list", "node_create", "node_rename", "node_transform", "node_property_set", "node_move",
    "node_delete", "parameters_list", "parameter_create", "parameter_get", "values_set", "values_reset",
    "binding_set_trs", "binding_keypoint", "binding_multi_edit", "mesh_edit", "deform_edit", "deformer_set",
    "depth_edit_apply", "edit_batch", "undo", "redo", "scene_pick", "bounds", "render", "animation_create",
    "animation_key_set", "animation_seek", "export_video_start", "export_video_status", "editor_state",
    "editor_dialog_answer", "editor_draft_resolve", "editor_quit",
];

pub fn in_core_profile(name: &str) -> bool {
    CORE_TOOLS.contains(&name) || studio_host::route(name)
}

/// What `tools/list`, `GET /api` and `/openapi.json` show `caller`. Every other tool stays callable by name. Part A6
/// leaves out the D aliases and, without a window, the `editor_*` tools for a modern caller.
pub fn list(caller: &Caller) -> Vec<Value> {
    let mut tools = crate::mcp::tool_list();
    if caller.tools == ToolProfile::Core {
        tools.retain(|tool| tool["name"].as_str().is_some_and(in_core_profile));
    }
    tools
}

/// Turns a `tools/call` of `tool_call` into the call it carries. Every transport does this first, so that routing,
/// approval and the revision check see the inner tool. Other messages stay as they are.
pub fn canonical_call(message: &mut Value) -> Result<(), ApiError> {
    if message["method"] != "tools/call" || message["params"]["name"] != "tool_call" {
        return Ok(());
    }
    let refuse = |text: &str| Err(ApiError::new("invalid_argument", text));
    let Some(call) = message["params"]["arguments"].as_object() else {
        return refuse("tool_call requires name");
    };
    if let Some(key) = call.keys().find(|key| !matches!(key.as_str(), "name" | "arguments")) {
        return refuse(&format!("unknown argument(s) for tool_call: {}", crate::mcp::echoed([key.as_str()])));
    }
    let Some(name) = call.get("name").and_then(Value::as_str) else {
        return refuse("tool_call requires name");
    };
    if name == "tool_call" {
        return refuse("tool_call cannot call itself");
    }
    let arguments = call.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let name = name.to_owned();
    message["params"]["name"] = json!(name);
    message["params"]["arguments"] = arguments;
    Ok(())
}

// Part A6 adds tool_search, tool_describe and tool_call.
pub(crate) const TOOLS: &[ModuleTool] = &[];

pub(crate) fn tools() -> Vec<Value> {
    Vec::new()
}

pub(crate) fn dispatch(_session: &mut Session, _op: &str, _request: &Value) -> Option<Result<Value, String>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_core_profile_shortens_the_list_and_the_default_does_not() {
        assert_eq!(list(&Caller::default()), crate::mcp::tool_list());
        let core = list(&Caller { tools: ToolProfile::Core, ..Caller::default() });
        assert!(core.iter().any(|tool| tool["name"] == "node_rename"));
        assert!(core.iter().all(|tool| in_core_profile(tool["name"].as_str().unwrap())));
    }

    #[test]
    fn a_wrapped_call_becomes_the_inner_call_once() {
        let call = |params: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params});
        let inner = call(json!({"name": "node_rename", "arguments": {"id": 1, "name": "x"}}));
        let mut message = call(json!({"name": "tool_call", "arguments": inner["params"]}));
        canonical_call(&mut message).unwrap();
        assert_eq!(message, inner);
        canonical_call(&mut message).unwrap();
        assert_eq!(message, inner, "an ordinary call is left alone");
        let mut bare = call(json!({"name": "tool_call", "arguments": {"name": "undo"}}));
        canonical_call(&mut bare).unwrap();
        assert_eq!(bare["params"], json!({"name": "undo", "arguments": {}}));
        for arguments in [json!({}), json!({"name": "tool_call"}), json!({"name": "undo", "argument": {}}), json!(3)] {
            let mut message = call(json!({"name": "tool_call", "arguments": arguments}));
            assert_eq!(canonical_call(&mut message).unwrap_err().code, "invalid_argument", "{arguments}");
        }
    }
}
