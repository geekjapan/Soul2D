//! `GET /openapi.json`: the tool definitions as an OpenAPI 3.1 document.

use serde_json::{json, Map, Value};

/// One path per tool of `tools` (definitions as `tools/list` gives them). `base` is the host's `http://address:port`.
pub fn document(tools: &[Value], base: &str) -> Value {
    let reply = |description: &str, schema: &str| json!({"description": description, "content": {"application/json": {
        "schema": {"$ref": format!("#/components/schemas/{schema}")}}}});
    let paths: Map<String, Value> = tools
        .iter()
        .filter_map(|tool| {
            let name = tool["name"].as_str()?;
            let mut operation = json!({
                "operationId": name,
                "description": tool["description"],
                "requestBody": {"content": {"application/json": {"schema": tool["inputSchema"]}}},
                "responses": {"200": reply("The call succeeded.", "Success"), "default": reply("The call failed.", "Failure")},
            });
            if let Some(title) = tool.get("title") {
                operation["summary"] = title.clone();
            }
            Some((format!("/api/{name}"), json!({"post": operation})))
        })
        .collect();
    json!({
        "openapi": "3.1.0",
        "info": {"title": "Soul2D", "version": env!("CARGO_PKG_VERSION")},
        "servers": [{"url": base}],
        "security": [{"bearer": []}],
        "paths": paths,
        "components": {
            "securitySchemes": {"bearer": {"type": "http", "scheme": "bearer"}},
            "schemas": {
                "Success": {"type": "object", "required": ["ok", "result"], "properties": {
                    "ok": {"const": true},
                    "result": {},
                    "revision": {"type": "integer"},
                    "poseRevision": {"type": "integer"},
                    "images": {"type": "array", "items": {"type": "object", "required": ["mimeType", "data"],
                        "properties": {"mimeType": {"type": "string"}, "data": {"type": "string", "contentEncoding": "base64"}}}},
                }},
                "Failure": {"type": "object", "required": ["ok", "error"], "properties": {
                    "ok": {"const": false},
                    "error": {"type": "object", "required": ["code", "message", "details"], "properties": {
                        "code": {"type": "string"}, "message": {"type": "string"}, "details": {"type": "object"}}},
                }},
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_path_with_its_own_schema() {
        let tools = crate::mcp::tool_list();
        let document = document(&tools, "http://127.0.0.1:8088");
        assert_eq!(document["paths"].as_object().unwrap().len(), tools.len());
        for tool in &tools {
            let operation = &document["paths"][format!("/api/{}", tool["name"].as_str().unwrap())]["post"];
            assert_eq!(operation["requestBody"]["content"]["application/json"]["schema"], tool["inputSchema"]);
        }
    }
}
