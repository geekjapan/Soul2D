//! Tools about the host rather than the document: `wait_for_change`, `host_shutdown`, `recovery_list` and
//! `recovery_restore` (parts B2 and B5). A host answers the first two before they reach a session; what is here
//! answers them for a session without one.

use crate::mcp::ModuleTool;
use crate::Session;
use serde_json::Value;

pub(crate) const TOOLS: &[ModuleTool] = &[];

/// Definitions of [`TOOLS`], made with `mcp::tool` and `mcp::closed_schema`.
pub(crate) fn tools() -> Vec<Value> {
    Vec::new()
}

pub(crate) fn dispatch(_session: &mut Session, _op: &str, _request: &Value) -> Option<Result<Value, String>> {
    None
}
