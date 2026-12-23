//! Editor tools whose schema and request checks live here instead of `mcp.rs` (parts C2 to C4). The window runs
//! the `editor.*` request that [`request`] makes; a host without a window refuses the tool.

use serde_json::Value;

/// Name and manifest `effect` of each tool of [`tools`].
pub(crate) const TOOLS: &[(&str, &str)] = &[];

/// Definitions, made with `mcp::tool` and `mcp::closed_schema`.
pub(crate) fn tools() -> Vec<Value> {
    Vec::new()
}

/// The `editor.*` request of a call to a tool of [`TOOLS`], or why its arguments are wrong; `None` for other tools.
/// The arguments the schema requires are there and none is undeclared.
pub(crate) fn request(_name: &str, _arguments: &Value) -> Option<Result<Value, String>> {
    None
}
