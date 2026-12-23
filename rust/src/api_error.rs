//! The error codes of `doc/agent-control.md` section 3, their HTTP status, and the code of a session's message.

use crate::editor_controller::{FILE_OP_BLOCKED_MESSAGE, UNSAVED_REPLACEMENT_MESSAGE};
use serde_json::{json, Value};

/// Every code a host answers with, and its HTTP status.
const CODES: &[(&str, u16)] = &[
    ("bad_request", 400),
    ("invalid_argument", 400),
    ("unsupported_protocol", 400),
    ("unauthorized", 401),
    ("forbidden_origin", 403),
    ("approval_required", 403),
    ("approval_denied", 403),
    ("person_only", 403),
    ("grant_required", 403),
    ("paused_by_operator", 403),
    ("held_by_operator", 403),
    ("unknown_tool", 404),
    ("not_found", 404),
    ("unknown_name", 404),
    ("unknown_actor", 404),
    ("method_not_allowed", 405),
    ("request_timeout", 408),
    ("length_required", 411),
    ("too_large", 413),
    ("result_too_large", 413),
    ("headers_too_large", 431),
    ("revision_conflict", 409),
    ("identity_conflict", 409),
    ("id_conflict", 409),
    ("unsaved_changes", 409),
    ("draft_open", 409),
    ("dialog_open", 409),
    ("no_document", 409),
    ("wrong_format", 409),
    ("cancelled", 409),
    // Refusals of the Studio.
    ("audio_locked", 409),
    ("browser_permission", 409),
    ("unmapped_channels", 409),
    ("unsupported_gesture", 409),
    ("guest_controls_pose", 409),
    ("clip_controls_pose", 409),
    ("too_many_clips", 409),
    ("limit_reached", 409),
    ("file_refused", 409),
    ("different_model", 409),
    ("not_ready", 409),
    ("program_locked", 409),
    ("already_active", 409),
    ("not_active", 409),
    ("dependency_failed", 409),
    ("render_refused", 409),
    ("browser_missing", 409),
    ("browser_sandbox", 409),
    ("operation_failed", 422),
    ("rate_limited", 429),
    ("internal_error", 500),
    ("needs_editor", 501),
    ("busy", 503),
    ("desk_offline", 503),
    ("studio_offline", 503),
    ("studio_starting", 503),
    ("studio_closing", 503),
    ("timeout", 504),
];

// Messages `classify` knows. Their sources use these constants, so the wording and the code cannot drift apart.
pub(crate) const UNKNOWN_TOOL: &str = "unknown tool: ";
pub(crate) const UNKNOWN_ARGUMENTS: &str = "unknown argument(s) for ";
pub(crate) const MISSING_ARGUMENTS: &str = "missing required argument(s) for ";
pub(crate) const ARGUMENTS_NOT_OBJECT: &str = "tool arguments must be an object";
pub(crate) const BAD_REVISION: &str = "expectedRevision must be an unsigned integer";
pub(crate) const NEEDS_EDITOR: &str = " needs the editor: this host has no window";
pub(crate) const DEFORM_PENDING: &str = "a deform refresh is still pending";
pub(crate) const NOT_FOR_CAN3: &str = "operation is not supported for the active CAN3 animation document";
pub(crate) const NOT_FOR_LIVE2D: &str = "operation is not supported for the active Live2D document";
/// An export that stopped because its client cancelled it or left.
pub(crate) const CANCELLED: &str = "the client cancelled the export; the files it had made were removed";
pub(crate) const PANICKED: &str = "internal panic while handling request";
/// How the revision refusals of the session end.
const REVISION_CONFLICT: &str = "revision conflict";
const REVISION_MISMATCH: &str = "expectedRevision does not match the document";
/// How the session ends a message about a node, parameter or clip that is not there.
const NOT_FOUND: &str = " was not found";

#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    pub code: &'static str,
    pub message: String,
    /// An object; empty when there is nothing to add.
    pub details: Value,
}

impl ApiError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self::with_details(code, message, json!({}))
    }

    pub fn with_details(code: &'static str, message: impl Into<String>, details: Value) -> Self {
        Self { code, message: message.into(), details }
    }

    pub fn status(&self) -> u16 {
        http_status(self.code)
    }

    /// The `error` object, the same over HTTP and MCP.
    pub fn error(&self) -> Value {
        json!({"code": self.code, "message": self.message, "details": self.details})
    }

    /// The body of a failed `/api` call.
    pub fn body(&self) -> Value {
        json!({"ok": false, "error": self.error()})
    }

    /// The result of a failed MCP `tools/call`.
    pub fn tool_result(&self) -> Value {
        json!({
            "isError": true,
            "content": [{"type": "text", "text": self.message}],
            "structuredContent": {"error": self.error()},
        })
    }
}

/// The code of a message the session or the editor refused a call with.
pub fn classify(message: String) -> ApiError {
    let text = message.as_str();
    let code = match text {
        ARGUMENTS_NOT_OBJECT | BAD_REVISION => "invalid_argument",
        DEFORM_PENDING => "busy",
        CANCELLED => "cancelled",
        NOT_FOR_CAN3 | NOT_FOR_LIVE2D => "wrong_format",
        PANICKED => "internal_error",
        FILE_OP_BLOCKED_MESSAGE => "draft_open",
        UNSAVED_REPLACEMENT_MESSAGE => "unsaved_changes",
        _ if text.starts_with(UNKNOWN_TOOL) => "unknown_tool",
        _ if text.starts_with(UNKNOWN_ARGUMENTS) || text.starts_with(MISSING_ARGUMENTS) => "invalid_argument",
        _ if text.ends_with(NEEDS_EDITOR) => "needs_editor",
        _ if text.ends_with(REVISION_CONFLICT) || text.ends_with(REVISION_MISMATCH) => "revision_conflict",
        _ if text.ends_with(NOT_FOUND) => "not_found",
        _ => "operation_failed",
    };
    ApiError::new(code, message)
}

/// The HTTP status of `code`; 500 for a code that is not in the table.
pub fn http_status(code: &str) -> u16 {
    CODES.iter().find(|(known, _)| *known == code).map_or(500, |(_, status)| *status)
}

/// `code` as the table holds it, for a code read from another host's reply.
pub fn known_code(code: &str) -> Option<&'static str> {
    CODES.iter().find(|(known, _)| *known == code).map(|(known, _)| *known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    fn refusal(session: &mut Session, name: &str, arguments: Value) -> Value {
        let reply = session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}})).unwrap();
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let error = &reply["result"]["structuredContent"]["error"];
        assert_eq!(error["message"], reply["result"]["content"][0]["text"], "{name}");
        error["code"].clone()
    }

    #[test]
    fn refusals_of_a_real_session_get_their_codes() {
        let mut session = Session::new();
        for (name, arguments, code) in [
            ("no_such_tool", json!({}), "unknown_tool"),
            ("node_rename", json!({"id": 1, "name": "x", "_no": 1}), "invalid_argument"),
            ("open", json!({}), "invalid_argument"),
            ("node_rename", json!({"id": 1, "name": "x", "expectedRevision": -1}), "invalid_argument"),
            ("node_rename", json!({"id": 1, "name": "x", "expectedRevision": 99}), "revision_conflict"),
            ("animation_audio_delete", json!({"name": "a", "index": 0, "expectedRevision": 99}), "revision_conflict"),
            ("node_get", json!({"id": 99}), "not_found"),
            ("editor_quit", json!({}), "needs_editor"),
            ("open", json!({"path": "/no/such/file.inx"}), "operation_failed"),
        ] {
            assert_eq!(refusal(&mut session, name, arguments), code, "{name}");
        }
    }

    #[test]
    fn every_code_is_listed_once_and_has_its_own_status() {
        for (index, (code, status)) in CODES.iter().enumerate() {
            assert!(CODES[..index].iter().all(|(other, _)| other != code), "{code} is listed twice");
            assert_eq!((http_status(code), known_code(code)), (*status, Some(*code)));
        }
        assert_eq!((http_status("made_up"), known_code("made_up")), (500, None));
    }
}
