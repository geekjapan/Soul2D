//! The VTuber Studio this process started or joined, and the way `studio_*` calls take to it.
//!
//! The calls need no session: the connection threads, the stdio host and `Session::handle_mcp` share one
//! [`StudioLink`] and forward through [`forward`], so a long wait in the Studio holds up no edit.

use crate::api_error::ApiError;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Child;
use std::sync::{Mutex, PoisonError};

/// Exists only where a Studio can be started; the Studio itself serves the others.
const START: &str = "studio_start";
const STUDIO_TOOLS: [&str; 17] = [
    START, "studio_status", "studio_picture", "studio_wait", "studio_pose", "studio_motion", "studio_say", "studio_stop",
    "studio_play", "studio_set", "studio_library", "studio_profile", "studio_record", "studio_broadcast", "studio_devices",
    "studio_guest", "studio_quit",
];

/// Whether [`forward`] answers the tool `name`.
pub fn route(name: &str) -> bool {
    STUDIO_TOOLS.contains(&name)
}

/// The definitions of the Studio tools, as `tools/list` gives them. Part S6 reads them from `tools/studio/tools.json`.
pub(crate) fn tools() -> Vec<Value> {
    Vec::new()
}

/// The manifest's `effect` of a Studio tool. Part S6 reads it from `tools/studio/tools.json`.
pub(crate) fn effect(_name: &str) -> Option<&'static str> {
    None
}

/// The open document, for a `studio_start` that names no model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentInfo {
    pub path: PathBuf,
    pub modified: bool,
}

#[allow(dead_code)] // part S6 makes and reads it
struct Running {
    /// `None` when the Studio was joined, not started.
    child: Option<Child>,
    address: SocketAddr,
    token: String,
}

/// At most one Studio, shared by every thread that forwards calls. Each method locks only to look at the slot:
/// [`StudioLink::call`] waits for the Studio without the lock.
#[derive(Default)]
pub struct StudioLink {
    running: Mutex<Option<Running>>,
}

impl StudioLink {
    /// Starts or joins a Studio (`studio_start`). `document` is the open one, `None` for a document with no file.
    pub fn start(&self, _args: &Value, _document: Option<DocumentInfo>) -> Result<Value, ApiError> {
        // Part S6 replaces this.
        Err(ApiError::new("studio_offline", "This build cannot start a VTuber Studio"))
    }

    /// Calls `tool` of the running Studio and blocks until it answers. The result is the `result` object of the
    /// Studio's `/api` reply, with the reply's `images` as its member `images`.
    pub fn call(&self, _tool: &str, _args: &Value) -> Result<Value, ApiError> {
        // Part S6 posts to a running Studio here.
        Err(ApiError::new("studio_offline", "No VTuber Studio is running. Call studio_start first"))
    }

    pub fn running(&self) -> bool {
        let mut slot = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        let ended = |running: &mut Running| {
            running.child.as_mut().is_some_and(|child| !matches!(child.try_wait(), Ok(None)))
        };
        if slot.as_mut().is_some_and(ended) {
            *slot = None;
        }
        slot.is_some()
    }
}

/// Runs a tool that [`route`] accepts and gives the result of its MCP `tools/call`. Blocks.
pub fn forward(link: &StudioLink, name: &str, arguments: &Value, document: Option<DocumentInfo>) -> Value {
    tool_result(if name == START { link.start(arguments, document) } else { link.call(name, arguments) })
}

/// Pictures become image content; the rest is text and `structuredContent`.
fn tool_result(outcome: Result<Value, ApiError>) -> Value {
    let mut result = match outcome {
        Ok(result) => result,
        Err(error) => return error.tool_result(),
    };
    let images = result.as_object_mut().and_then(|result| result.remove("images"));
    let mut content: Vec<Value> = images.as_ref().and_then(Value::as_array).into_iter().flatten()
        .map(|image| json!({"type": "image", "mimeType": image["mimeType"], "data": image["data"]}))
        .collect();
    content.push(json!({"type": "text", "text": result.to_string()}));
    json!({"isError": false, "content": content, "structuredContent": result})
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use std::sync::Arc;

    #[test]
    fn a_studio_call_is_answered_studio_offline_and_leaves_the_session_alone() {
        fn shared<T: Send + Sync>(_: &T) {}
        let mut session = Session::new();
        shared(session.studio());
        assert!(!session.studio().running());
        let before = session.snapshot();
        for name in STUDIO_TOOLS {
            let reply = session.handle_mcp(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {"name": name}})).unwrap();
            assert_eq!(reply["result"]["isError"], true, "{name}");
            assert_eq!(reply["result"]["structuredContent"]["error"]["code"], "studio_offline", "{name}");
        }
        assert_eq!(session.snapshot(), before);
        let link = session.studio().clone();
        session.handle_request(&json!({"op": "new"}));
        assert!(Arc::ptr_eq(&link, session.studio()), "a new document keeps the Studio");
    }

    #[test]
    fn a_picture_is_image_content_and_its_facts_are_structured() {
        let reply = tool_result(Ok(json!({"frame": 7, "images": [{"mimeType": "image/jpeg", "data": "AA=="}]})));
        assert_eq!(reply["content"][0], json!({"type": "image", "mimeType": "image/jpeg", "data": "AA=="}));
        assert_eq!(reply["structuredContent"], json!({"frame": 7}));
        assert_eq!(reply["content"][1]["text"], r#"{"frame":7}"#);
    }
}
