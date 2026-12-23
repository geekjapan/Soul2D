//! How much of a result a caller gets (part A3). Failures are `ApiError::tool_result`.

use crate::api_error::ApiError;
use crate::caller::{Caller, ReplyMode};
use serde_json::Value;

/// The mode of one call: what its `reply` argument says, else the caller's own.
#[allow(dead_code)] // part A3 calls it from mcp::call_tool
pub(crate) fn mode(caller: &Caller, arguments: &Value) -> Result<ReplyMode, ApiError> {
    match &arguments["reply"] {
        Value::Null => Ok(caller.reply),
        Value::String(mode) if mode == "full" => Ok(ReplyMode::Full),
        Value::String(mode) if mode == "brief" => Ok(ReplyMode::Brief),
        _ => Err(ApiError::new("invalid_argument", "reply must be full or brief")),
    }
}
