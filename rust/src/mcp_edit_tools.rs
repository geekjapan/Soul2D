//! Core tools and extended operations whose schema and code live outside `mcp.rs` and `lib.rs` (part D).

use crate::mcp::ModuleTool;
use crate::Session;
use serde_json::Value;

pub(crate) const TOOLS: &[ModuleTool] = &[];

/// Definitions of [`TOOLS`], made with `mcp::tool` and `mcp::closed_schema`.
pub(crate) fn tools() -> Vec<Value> {
    Vec::new()
}

/// A change to the input schema of a tool that `mcp.rs` defines.
#[allow(dead_code)] // part D makes them
pub(crate) struct Patch {
    pub tool: &'static str,
    /// An object of property schemas, each added or put in place of the old one.
    pub properties: Value,
    /// Arguments that stop being required.
    pub optional: &'static [&'static str],
}

impl Patch {
    pub(crate) fn apply(self, tools: &mut [Value]) {
        let tool = tools.iter_mut().find(|tool| tool["name"] == self.tool).expect("a patch names a listed tool");
        let schema = &mut tool["inputSchema"];
        let declared = schema["properties"].as_object_mut().expect("a tool schema has properties");
        declared.extend(self.properties.as_object().expect("a patch has an object of properties").clone());
        if let Some(required) = schema["required"].as_array_mut() {
            required.retain(|key| !self.optional.iter().any(|name| key == name));
        }
    }
}

pub(crate) fn patches() -> Vec<Patch> {
    Vec::new()
}

/// Runs `op` when it belongs to this module. It sees every operation before `lib.rs` does, after the revision and
/// document format checks, so it can also take over a call that uses a patched argument. `None` leaves `op` to `lib.rs`.
pub(crate) fn dispatch(_session: &mut Session, _op: &str, _request: &Value) -> Option<Result<Value, String>> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_patch_adds_properties_and_relaxes_required_ones() {
        let mut tools = crate::mcp::tool_list();
        let schema = |tools: &[Value]| {
            tools.iter().find(|tool| tool["name"] == "animation_motionsync_status").unwrap()["inputSchema"].clone()
        };
        assert_eq!(schema(&tools)["required"], json!(["job"]));
        let job = schema(&tools)["properties"]["job"].clone();
        Patch { tool: "animation_motionsync_status", properties: json!({"extra": {"type": "boolean"}}), optional: &["job"] }
            .apply(&mut tools);
        assert_eq!(schema(&tools)["properties"], json!({"job": job, "extra": {"type": "boolean"}}));
        assert_eq!(schema(&tools)["required"], json!([]));
    }
}
