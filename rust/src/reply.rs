//! How much of a result a caller gets. Failures are `ApiError::tool_result`.
//!
//! A caller that asks for nothing special and speaks a protocol before 2025-06-18 gets every result as the operation
//! gave it. A brief reply leaves out the model and what else a client can read when it needs it, and never builds it.

use crate::api_error::ApiError;
use crate::caller::{Caller, ReplyMode};
use crate::{count_nodes, find_parameter, nodes, parameter_count, Session};
use serde_json::{json, Map, Value};

/// JSON bytes of a result, images aside, above which a modern caller has to ask for it with `reply: "full"`.
const RESULT_LIMIT: usize = 256 * 1024;
/// JSON bytes above which the text block of an MCP result only points to `structuredContent`.
const TEXT_LIMIT: usize = 32 * 1024;
/// JSON bytes of a changed value that a brief node or parameter still shows.
const CHANGED_LIMIT: usize = 1024;
/// Parts of a node or parameter that no brief reply shows, changed or not.
const HEAVY: [&str; 4] = ["mesh", "children", "bindings", "vertices"];
/// What a brief snapshot leaves out, whatever the document.
const OMITTED: [&str; 14] = [
    "model", "values", "previewDeformation", "history", "physics.pathDeformation", "randomPose.parameters", "depthDraw",
    "partSplit", "clipboard", "animationClipboard", "parameterClipboard", "bindingClipboard", "nativePlayback.parameters",
    "motion3Library",
];

/// The mode of one call: what its `reply` argument says, else the caller's own. Asking for the snapshot is asking
/// for the model, so only `reply` makes that one brief.
pub(crate) fn mode(caller: &Caller, arguments: &Value) -> Result<ReplyMode, ApiError> {
    match &arguments["reply"] {
        Value::Null if arguments["op"] == "snapshot" => Ok(ReplyMode::Full),
        Value::Null => Ok(caller.reply),
        Value::String(mode) if mode == "full" => Ok(ReplyMode::Full),
        Value::String(mode) if mode == "brief" => Ok(ReplyMode::Brief),
        _ => Err(ApiError::new("invalid_argument", "reply must be full or brief")),
    }
}

/// The text block of a successful MCP result: the JSON, or for a modern caller of a long one where to find it.
pub(crate) fn text(caller: &Caller, result: &Value) -> String {
    let text = result.to_string();
    if !caller.modern || text.len() <= TEXT_LIMIT {
        return text;
    }
    let bytes = text.len() as f64;
    let size = if bytes < 1e6 { format!("{:.0} KB", bytes / 1e3) } else { format!("{:.1} MB", bytes / 1e6) };
    format!("{size} JSON result in structuredContent")
}

/// The length of `result` as JSON without its picture.
fn json_bytes(result: &Value) -> usize {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    // Neither the writer nor a `Value` can fail.
    let _ = serde_json::to_writer(&mut count, result);
    count.0 - result["png"].as_str().map_or(0, str::len)
}

impl Session {
    /// Fits the response of one operation to its caller. `effect` is the operation's, `edited` whether it moved the
    /// document revision.
    pub(crate) fn shape_reply(
        &mut self, request: &Value, mode: ReplyMode, effect: Option<&str>, edited: bool, mut response: Value,
    ) -> Value {
        if response["succeeded"] != true {
            return response;
        }
        // The operation answered before it was counted.
        if let Some(pose_revision) = response["result"].get_mut("poseRevision") {
            *pose_revision = json!(self.pose_revision);
        }
        // A read answers with what was asked for, unless the call itself asks for less.
        let echoes = matches!(effect, Some("document-edit" | "import")) || request["reply"] == "brief";
        if mode == ReplyMode::Brief && echoes && request["op"] != "snapshot" {
            self.shorten(&mut response["result"], edited);
        }
        if !self.caller.modern {
            return response;
        }
        let mut result = match response["result"].take() {
            Value::Object(result) => result,
            Value::Null => Map::new(),
            Value::Array(items) => Map::from_iter([("items".to_owned(), Value::Array(items))]),
            value => Map::from_iter([("value".to_owned(), value)]),
        };
        result.entry("revision").or_insert(json!(self.revision));
        result.entry("poseRevision").or_insert(json!(self.pose_revision));
        let result = Value::Object(result);
        let bytes = json_bytes(&result);
        if bytes <= RESULT_LIMIT || request["reply"] == "full" {
            response["result"] = result;
            return response;
        }
        let hint = match request["op"].as_str() {
            Some("snapshot") => "Read a part with nodes_list, parameters_list, animations_list or node_get, or pass \
                reply:\"brief\"; reply:\"full\" gives all of it",
            Some("parameters") => "Pass reply:\"full\", or use parameters_list",
            _ => "Pass reply:\"full\"",
        };
        if effect == Some("-") {
            return crate::error(&self.fail("result_too_large",
                format!("the result has {bytes} bytes of JSON, more than {RESULT_LIMIT}"),
                json!({"bytes": bytes, "limit": RESULT_LIMIT, "hint": hint})));
        }
        // The operation has run, so this is no refusal.
        response["result"] = json!({"revision": self.revision, "poseRevision": self.pose_revision,
            "omitted": ["result"], "bytes": bytes, "hint": hint});
        response
    }

    /// Replaces every whole node and parameter inside `value` with its short form.
    pub(crate) fn shorten(&self, value: &mut Value, edited: bool) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|item| self.shorten(item, edited)),
            Value::Object(object) => {
                let id = object.get("uuid").and_then(Value::as_u64).and_then(|id| u32::try_from(id).ok());
                let before = self.history_position.checked_sub(1).filter(|_| edited)
                    .map(|position| &self.history[position].model);
                match id {
                    Some(id) if object.contains_key("type") && object.contains_key("enabled")
                        // A batch passes on what its edits have shortened.
                        && !object.contains_key("childCount") => {
                        let mut short = json!({"uuid": id, "name": object["name"], "type": object["type"],
                            "enabled": object["enabled"],
                            "childCount": object.get("children").and_then(Value::as_array).map_or(0, Vec::len)});
                        keep_changed(&mut short, object, before.and_then(|model| nodes::find_node(model, id)));
                        *value = short;
                    }
                    Some(id) if object.contains_key("axis_points") => {
                        let before = before.and_then(|model| find_parameter(model, id));
                        let mut short = self.parameter_row(&Value::Object(object.clone()));
                        keep_changed(&mut short, object, before);
                        *value = short;
                    }
                    _ => object.values_mut().for_each(|item| self.shorten(item, edited)),
                }
            }
            _ => {}
        }
    }

    /// One INX parameter as `parameters_list` shows it.
    pub(crate) fn parameter_row(&self, parameter: &Value) -> Value {
        let dimensions = if parameter["is_vec2"] == true { 2 } else { 1 };
        let axes = |values: &Value| values.as_array().map(|values| values.iter().take(dimensions).cloned().collect::<Vec<_>>());
        let default = axes(&parameter["defaults"]);
        let value = parameter["uuid"].as_u64().and_then(|id| u32::try_from(id).ok())
            .and_then(|id| self.effective_values().get(&id))
            .map(|value| value[..dimensions].iter().map(|value| json!(value)).collect())
            .or_else(|| default.clone());
        json!({"id": parameter["uuid"], "name": parameter["name"], "dimensions": dimensions,
            "min": axes(&parameter["min"]), "max": axes(&parameter["max"]), "default": default, "value": value,
            "bindings": parameter["bindings"].as_array().map_or(0, Vec::len)})
    }

    /// `snapshot()` without what makes it large; `omitted` names what is missing.
    pub(crate) fn brief_snapshot(&self) -> Value {
        let model = &self.document.model;
        let len = |key: &str| model[key].as_array().map_or(0, Vec::len);
        let (name, counts) = if self.document.is_native() {
            (&model["name"], json!({"sources": len("sources"), "parameters": len("parameters"), "motions": self.native_motions.len()}))
        } else if self.document.is_animation() {
            (&model["name"], json!({"scenes": len("scenes")}))
        } else {
            (&model["meta"]["name"], json!({"nodes": count_nodes(&model["nodes"]), "parameters": parameter_count(model),
                "animations": model["animations"].as_object().map_or(0, Map::len)}))
        };
        let mut brief = self.small_state();
        brief["name"] = name.clone();
        brief["projectPath"] = json!(self.file_path.as_ref().map(|path| path.to_string_lossy()));
        brief["poseRevision"] = json!(self.pose_revision);
        brief["counts"] = counts;
        brief["omitted"] = json!(OMITTED);
        if let Some(pose) = brief["randomPose"].as_object_mut() {
            pose.remove("parameters");
        }
        brief
    }
}

/// Adds to `short` the parts of `whole` that differ from `before`, except the large ones.
fn keep_changed(short: &mut Value, whole: &Map<String, Value>, before: Option<&Value>) {
    let Some(before) = before else { return };
    for (key, value) in whole {
        if !HEAVY.contains(&key.as_str()) && before.get(key) != Some(value) && json_bytes(value) <= CHANGED_LIMIT {
            short[key] = value.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_result_is_refused_for_a_read_and_left_out_for_an_edit_unless_asked_for() {
        let mut session = Session::new();
        let long = "x".repeat(RESULT_LIMIT);
        let created = session.handle_request(&json!({"op": "parameter.create", "dimensions": 1, "name": long}));
        assert_eq!(created["succeeded"], true);
        let mut ask = |request: Value| session.with_caller(Caller::api("agent"), |session| {
            let reply = session.handle_request(&request);
            let error = reply["message"].as_str().map(|message| session.failure(message.to_owned()));
            (reply["result"].clone(), error)
        });
        let (_, refused) = ask(json!({"op": "parameters"}));
        let refused = refused.unwrap();
        assert_eq!(refused.code, "result_too_large");
        assert_eq!(refused.details["limit"], RESULT_LIMIT);
        assert!(refused.details["bytes"].as_u64().unwrap() > RESULT_LIMIT as u64);
        assert!(refused.details["hint"].as_str().unwrap().contains("parameters_list"));
        assert_eq!(ask(json!({"op": "parameters", "reply": "full"})).0["items"][0]["name"], json!(long));
        let id = ask(json!({"op": "parameters", "reply": "full"})).0["items"][0]["uuid"].clone();
        // The new name is as long as the old one, so even the short form is above the limit.
        let (edited, error) = ask(json!({"op": "parameter.rename", "id": id, "name": "y".repeat(RESULT_LIMIT)}));
        assert_eq!((error, &edited["omitted"], &edited["revision"]), (None, &json!(["result"]), &json!(2)));
        // An old caller has no limit.
        assert_eq!(session.handle_request(&json!({"op": "parameters"}))["succeeded"], true);
    }

    #[test]
    fn a_stale_edit_says_both_revisions() {
        let mut session = Session::new();
        let reply = session.handle_request(&json!({"op": "undo", "expectedRevision": 3}));
        let error = session.failure(reply["message"].as_str().unwrap().to_owned());
        assert_eq!((error.code, error.details), ("revision_conflict", json!({"expected": 3, "actual": 0})));
    }

    #[test]
    fn a_picture_does_not_count_and_a_long_text_points_to_the_structured_result() {
        assert_eq!(json_bytes(&json!({"png": "x".repeat(999), "a": 1})), r#"{"a":1,"png":""}"#.len());
        let long = json!({"a": "x".repeat(TEXT_LIMIT)});
        assert_eq!(text(&Caller::default(), &long), long.to_string());
        assert_eq!(text(&Caller::api(""), &json!({"a": 1})), r#"{"a":1}"#);
        assert_eq!(text(&Caller::api(""), &long), "33 KB JSON result in structuredContent");
    }
}
