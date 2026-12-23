//! The JSON Lines host: one request per input line, one response per output line. A line is a session operation
//! (`{"op":…}`), an MCP tool call (`{"tool":…,"arguments":{…},"id":…}`) or `{"tools":"list"}`.

use crate::api_error::ApiError;
use crate::caller::{Caller, Surface};
use crate::{mcp_discovery, Session};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Serves `session` until the input ends or the output closes.
pub fn serve(session: &mut Session, mut input: impl BufRead, mut output: impl Write) {
    let mut line = Vec::new();
    while input.read_until(b'\n', &mut line).is_ok_and(|read| read > 0) {
        let response = match std::str::from_utf8(&line).map(|line| line.trim_end_matches(['\r', '\n'])) {
            Ok(line) if line.trim().is_empty() => None,
            Ok(line) => Some(answer(session, line)),
            Err(error) => Some(invalid(&error)),
        };
        line.clear();
        if response.is_some_and(|response| writeln!(output, "{response}").and_then(|()| output.flush()).is_err()) {
            break;
        }
    }
}

/// The response to one line.
pub fn answer(session: &mut Session, line: &str) -> Value {
    let request = match serde_json::from_str::<Value>(line) {
        Ok(request) => request,
        Err(error) => return invalid(&error),
    };
    let caller = Caller { surface: Surface::Jsonl, ..Caller::default() };
    if request.get("op").is_some() || (request.get("tool").is_none() && request.get("tools").is_none()) {
        return session.with_caller(caller, |session| session.handle_request(&request));
    }
    let mut response = session.with_caller(caller, |session| tool_line(session, &request))
        .unwrap_or_else(|error| failure(&error.message, error.error()));
    if let Some(id) = request.get("id") {
        response["id"] = id.clone();
    }
    response
}

fn invalid(error: &dyn std::fmt::Display) -> Value {
    json!({
        "succeeded": false,
        "status": "error",
        "message": format!("invalid JSON: {error}"),
        "result": null,
    })
}

fn failure(message: &str, error: Value) -> Value {
    json!({"succeeded": false, "status": "error", "message": message, "error": error, "result": null})
}

fn tool_line(session: &mut Session, request: &Value) -> Result<Value, ApiError> {
    let refuse = |message: &str| Err(ApiError::new("bad_request", message));
    let listing = request.get("tools").is_some();
    let known: &[&str] = if listing { &["tools", "id"] } else { &["tool", "arguments", "id"] };
    if request.as_object().into_iter().flatten().any(|(key, _)| !known.contains(&key.as_str())) {
        return refuse(r#"a line is {"op":...}, {"tool":NAME,"arguments":{...},"id":...} or {"tools":"list","id":...}"#);
    }
    if listing {
        if request["tools"] != "list" {
            return refuse(r#"tools must be "list""#);
        }
        return Ok(json!({"succeeded": true, "status": "ok", "result": {"tools": mcp_discovery::list(&session.caller)}}));
    }
    if !request["tool"].is_string() {
        return refuse("tool must be a tool name");
    }
    let arguments = request.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let mut message = json!({"jsonrpc": "2.0", "id": 0, "method": "tools/call",
        "params": {"name": request["tool"], "arguments": arguments}});
    mcp_discovery::canonical_call(&mut message)?;
    let mut reply = session.handle_host_mcp(&message).unwrap_or_default();
    if let Some(message) = reply["error"]["message"].as_str() {
        return Err(ApiError::new("internal_error", message));
    }
    let mut result = reply["result"].take();
    let text = result["content"].as_array().into_iter().flatten().find_map(|item| item["text"].as_str())
        .unwrap_or_default().to_owned();
    if result["isError"] == true {
        return Ok(match result["structuredContent"]["error"].take() {
            Value::Null => failure(&text, session.failure(text.clone()).error()),
            error => failure(&text, error),
        });
    }
    let images: Vec<Value> = result["content"].as_array().into_iter().flatten().filter(|item| item["type"] == "image")
        .map(|item| json!({"mimeType": item["mimeType"], "data": item["data"]})).collect();
    let value = match result["structuredContent"].take() {
        // MCP carries only an object there, so a list or a scalar is in the text.
        Value::Null => serde_json::from_str(&text).unwrap_or(Value::String(text)),
        value => value,
    };
    let mut response = json!({"succeeded": true, "status": "ok", "result": value});
    if !images.is_empty() {
        response["images"] = json!(images);
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_line_keeps_unsaved_work_and_an_op_line_is_the_session_itself() {
        let mut session = Session::new();
        let mut ask = |line: Value| answer(&mut session, &line.to_string());
        let edit = json!({"op": "node.create", "className": "Node"});
        assert_eq!(ask(edit.clone())["succeeded"], true);
        let refused = ask(json!({"tool": "new", "id": 7}));
        assert_eq!((&refused["succeeded"], &refused["error"]["code"], &refused["id"]),
            (&json!(false), &json!("unsaved_changes"), &json!(7)));
        let revision = refused["error"]["details"]["revision"].clone();
        let stale = ask(json!({"tool": "new", "arguments": {"discardUnsaved": true, "expectedRevision": 99}}));
        assert_eq!(stale["error"]["code"], "revision_conflict");
        let given_up = ask(json!({"tool": "new", "arguments": {"discardUnsaved": true, "expectedRevision": revision}}));
        assert_eq!(given_up["succeeded"], true, "{given_up}");
        assert_eq!(ask(edit)["succeeded"], true);
        assert_eq!(ask(json!({"op": "new"}))["succeeded"], true);
    }
}
