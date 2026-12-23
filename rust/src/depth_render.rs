//! `depth_render`: the depth heat map of the editor as a picture (part D1). The colours are
//! `depth_draw::depth_ramp_color`.

use crate::Session;
use serde_json::Value;

/// `{target, width, height, path?}` to `{png, …}`, the shape `mcp::call_tool` turns into image content.
#[allow(dead_code)] // part D1 calls it from mcp_edit_tools::dispatch
pub(crate) fn render(_session: &Session, _request: &Value) -> Result<Value, String> {
    Err("depth_render is not implemented".into())
}
