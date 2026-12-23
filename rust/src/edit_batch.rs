//! `edit_batch`, `values_set` and `parameters_list` (part A5).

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
