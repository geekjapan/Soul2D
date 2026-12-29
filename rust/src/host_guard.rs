//! The rule the hosts put before a call that replaces or closes the open document.

use crate::api_error::{ApiError, BAD_REVISION};
use crate::Session;
use serde_json::{json, Value};

/// Operations that discard the open document.
const REPLACING: &[&str] = &[
    "new", "live2d.animation.create", "open", "import.psd", "import.kra", "import.iki", "import.model3", "import.inp",
    "import.folder", "editor.recovery.restore", "recovery.restore", "editor.quit", "host.shutdown",
];

/// The refusal of a call that was written for another revision of the document.
pub(crate) fn stale_revision(expected: u64, actual: u64) -> ApiError {
    ApiError::with_details("revision_conflict", "model edit revision conflict", json!({"expected": expected, "actual": actual}))
}

pub(crate) fn replaces(request: &Value) -> bool {
    request["op"].as_str().is_some_and(|op| REPLACING.contains(&op))
}

/// Refuses a `request` that would discard unsaved work, unless it carries `discardUnsaved: true` and the
/// `expectedRevision` of the document it discards. `Session::handle_request` does not ask; the hosts do.
pub fn replacement(modified: bool, revision: u64, request: &Value) -> Result<(), ApiError> {
    if !replaces(request) {
        return Ok(());
    }
    let discard = match &request["discardUnsaved"] {
        Value::Null => false,
        Value::Bool(discard) => *discard,
        _ => return Err(ApiError::new("invalid_argument", "discardUnsaved must be a boolean")),
    };
    if discard {
        let expected = match &request["expectedRevision"] {
            Value::Null => return Err(ApiError::new("invalid_argument", "discardUnsaved needs expectedRevision")),
            value => value.as_u64().ok_or_else(|| ApiError::new("invalid_argument", BAD_REVISION))?,
        };
        if expected != revision {
            return Err(stale_revision(expected, revision));
        }
    } else if modified {
        return Err(ApiError::with_details("unsaved_changes",
            "The document has unsaved changes. Save it, or pass discardUnsaved:true with expectedRevision",
            json!({"revision": revision})));
    }
    Ok(())
}

impl Session {
    /// [`Session::handle_mcp`] for a host without a window that serves clients: [`replacement`] comes first.
    pub fn handle_host_mcp(&mut self, message: &Value) -> Option<Value> {
        crate::mcp::handle_mcp(self, message, |session, call| {
            // Comparing the document with its saved state is not free, so only the calls that need it pay.
            if replaces(call) {
                replacement(session.is_modified(), session.revision, call)
                    .map_err(|error| session.fail(error.code, error.message, error.details))?;
            }
            Ok(None)
        }, |_, _| {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_keeps_unsaved_work_that_a_library_call_discards() {
        let mut session = Session::new();
        assert_eq!(session.handle_request(&json!({"op": "node.create", "className": "Node"}))["succeeded"], true);
        let new = |arguments: Value| json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "new", "arguments": arguments}});
        let revision = session.revision;
        let refused = session.handle_host_mcp(&new(json!({}))).unwrap();
        assert_eq!(refused["result"]["isError"], true, "{refused}");
        let message = refused["result"]["content"][0]["text"].as_str().unwrap().to_owned();
        assert_eq!(session.failure(message).code, "unsaved_changes");
        assert_eq!(session.revision, revision);
        let discard = new(json!({"discardUnsaved": true, "expectedRevision": revision}));
        assert_eq!(session.handle_host_mcp(&discard).unwrap()["result"]["isError"], false);
        session.handle_request(&json!({"op": "node.create", "className": "Node"}));
        assert_eq!(session.handle_mcp(&new(json!({}))).unwrap()["result"]["isError"], false);
    }

    #[test]
    fn unsaved_work_is_discarded_only_on_request_and_at_the_right_revision() {
        let code = |modified, request: Value| replacement(modified, 7, &request).err().map(|error| error.code);
        assert_eq!(code(true, json!({"op": "node.rename"})), None);
        assert_eq!(code(false, json!({"op": "open"})), None);
        assert_eq!(code(true, json!({"op": "open"})), Some("unsaved_changes"));
        assert_eq!(code(true, json!({"op": "open", "discardUnsaved": false, "expectedRevision": 7})), Some("unsaved_changes"));
        assert_eq!(code(true, json!({"op": "open", "discardUnsaved": true})), Some("invalid_argument"));
        assert_eq!(code(true, json!({"op": "open", "discardUnsaved": true, "expectedRevision": 6})), Some("revision_conflict"));
        assert_eq!(code(true, json!({"op": "open", "discardUnsaved": true, "expectedRevision": 7})), None);
        assert_eq!(code(true, json!({"op": "open", "discardUnsaved": 1, "expectedRevision": 7})), Some("invalid_argument"));
    }
}
